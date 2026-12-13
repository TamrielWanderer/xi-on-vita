//! Discord Rich Presence for the launcher: "In the launcher", then the update and the sign-in when
//! Play is pressed. Once the game runs the launcher lets go and host64 shows the game (main menu,
//! character, zone: host/discord.c in xi-on-anything). host64 gets the launcher's start time and
//! the server's name (FFXI_DISCORD_START, FFXI_DISCORD_SERVER), so the elapsed time runs on.
//!
//! No SDK, the same wire format as host64: the Discord client's local socket (discord-ipc-0..9 in
//! the temp folders, \\.\pipe\discord-ipc-N on Windows), each frame a u32 opcode and a u32 length
//! (both little-endian) then JSON. Opcode 0 is the handshake, 1 a command. Discord answers each
//! frame, and one worker thread waits for the answer. FFXI_DISCORD=0 turns it off, for both.

use crate::config::{Account, Profile};
use serde_json::json;
use std::io::{Read, Write};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The Discord app ("Final Fantasy XI") whose name and art the profile shows. Same as host64's.
const APP_ID: &str = "1555045037211910154";
/// Discord takes about 5 activities in 20 s.
const MIN_SEND: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(15);
const RESEND: Duration = Duration::from_secs(60);

#[derive(Clone, PartialEq)]
struct Activity {
    details: String,
    state: String,
}

struct Shared {
    /// What the profile should show. None while the game shows its own.
    want: Option<Activity>,
    /// The server of the game being started, None in the launcher.
    server: Option<String>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared { want: None, server: None });
static START: OnceLock<u64> = OnceLock::new();

fn on() -> bool {
    cfg!(desktop) && std::env::var("FFXI_DISCORD").as_deref() != Ok("0")
}

fn app_id() -> String {
    std::env::var("FFXI_DISCORD_APP_ID").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| APP_ID.into())
}

/// When the launcher opened, in Unix seconds. host64's elapsed time starts here too.
pub fn start_secs() -> u64 {
    *START.get_or_init(|| SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0))
}

/// The server's name as the profile shows it.
pub fn server_label(account: &Account) -> String {
    if !account.is_lsb() {
        let label = crate::provider::call("account.label", serde_json::json!({ "account": account }));
        return label.ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    }
    if account.profile != Profile::None {
        account.profile.name().into()
    } else {
        account.server.trim().into()
    }
}

fn set(details: &str, state: &str) {
    SHARED.lock().unwrap().want = Some(Activity { details: details.into(), state: state.into() });
}

/// Starts the worker and shows "In the launcher".
pub fn start() {
    start_secs();
    if !on() {
        return;
    }
    set("In the launcher", "");
    thread::spawn(worker);
}

/// Play was pressed for `account`.
pub fn begin_play(account: &Account) {
    let server = server_label(account);
    set("Starting the game", &server);
    SHARED.lock().unwrap().server = Some(server);
}

/// The launch's progress (game.rs state): the update, the sign-in, then the game takes over.
pub fn game_state(state: &str) {
    let mut s = SHARED.lock().unwrap();
    let Some(server) = s.server.clone() else { return };
    match state {
        "updating" | "installing" => s.want = Some(Activity { details: "Updating the game".into(), state: server }),
        "signing-in" => s.want = Some(Activity { details: "Signing in".into(), state: server }),
        "running" => s.want = None,
        _ => {}
    }
}

/// The game exited, or never started.
pub fn end_play() {
    SHARED.lock().unwrap().server = None;
    set("In the launcher", "");
}

trait Pipe: Read + Write + Send {}
impl<T: Read + Write + Send> Pipe for T {}

#[cfg(windows)]
fn open() -> Option<Box<dyn Pipe>> {
    (0..10).find_map(|i| {
        let path = format!(r"\\.\pipe\discord-ipc-{i}");
        let f = std::fs::OpenOptions::new().read(true).write(true).open(path).ok()?;
        Some(Box::new(f) as Box<dyn Pipe>)
    })
}

#[cfg(unix)]
fn open() -> Option<Box<dyn Pipe>> {
    use std::os::unix::net::UnixStream;
    let mut dirs: Vec<String> = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
        .iter()
        .filter_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .collect();
    dirs.push("/tmp".into());
    for dir in dirs {
        for i in 0..10 {
            let path = std::path::Path::new(&dir).join(format!("discord-ipc-{i}"));
            if let Ok(s) = UnixStream::connect(path) {
                // a Discord that stops answering must not hold the worker forever
                let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
                return Some(Box::new(s));
            }
        }
    }
    None
}

#[cfg(not(any(unix, windows)))]
fn open() -> Option<Box<dyn Pipe>> {
    None
}

/// Sends a frame and reads Discord's answer.
fn call(pipe: &mut dyn Pipe, op: u32, body: &serde_json::Value) -> std::io::Result<()> {
    let body = body.to_string();
    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend_from_slice(&op.to_le_bytes());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(body.as_bytes());
    pipe.write_all(&frame)?;
    let mut head = [0u8; 8];
    pipe.read_exact(&mut head)?;
    let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
    let mut answer = vec![0u8; len.min(1 << 16)];
    pipe.read_exact(&mut answer)?;
    // opcode 2: Discord closed the connection (a bad app id, say)
    if u32::from_le_bytes([head[0], head[1], head[2], head[3]]) == 2 {
        return Err(std::io::Error::other(String::from_utf8_lossy(&answer).into_owned()));
    }
    Ok(())
}

fn connect() -> Option<Box<dyn Pipe>> {
    let mut pipe = open()?;
    match call(pipe.as_mut(), 0, &json!({ "v": 1, "client_id": app_id() })) {
        Ok(()) => {
            eprintln!("discord: connected");
            Some(pipe)
        }
        Err(e) => {
            eprintln!("discord: handshake failed: {e}");
            None
        }
    }
}

fn set_activity(pipe: &mut dyn Pipe, a: &Activity, nonce: u64) -> std::io::Result<()> {
    let mut activity = json!({
        "details": a.details,
        "timestamps": { "start": start_secs() },
        "assets": { "large_image": "logo", "large_text": "Final Fantasy XI" },
    });
    // Discord refuses a state under 2 characters
    if a.state.chars().count() >= 2 {
        activity["state"] = json!(a.state.chars().take(128).collect::<String>());
    }
    let msg = json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": std::process::id(), "activity": activity },
        "nonce": nonce.to_string(),
    });
    call(pipe, 1, &msg)
}

fn worker() {
    let mut pipe: Option<Box<dyn Pipe>> = None;
    let mut sent: Option<Activity> = None;
    let (mut next_try, mut last_send) = (Instant::now(), None::<Instant>);
    let mut nonce = 0u64;
    loop {
        thread::sleep(Duration::from_millis(500));
        let want = SHARED.lock().unwrap().want.clone();
        let Some(want) = want else {
            // the game shows its own: closing the socket clears ours
            if pipe.take().is_some() {
                eprintln!("discord: the game has it now");
            }
            sent = None;
            continue;
        };
        // the same activity again each minute: it finds a Discord that restarted
        let fresh = last_send.is_some_and(|t| t.elapsed() < RESEND);
        if (sent.as_ref() == Some(&want) && fresh) || last_send.is_some_and(|t| t.elapsed() < MIN_SEND) {
            continue;
        }
        if pipe.is_none() {
            if Instant::now() < next_try {
                continue;
            }
            next_try = Instant::now() + RETRY;
            pipe = connect();
        }
        let Some(p) = pipe.as_mut() else { continue };
        nonce += 1;
        match set_activity(p.as_mut(), &want, nonce) {
            Ok(()) => {
                sent = Some(want);
                last_send = Some(Instant::now());
            }
            Err(e) => {
                eprintln!("discord: disconnected: {e}");
                pipe = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want() -> Option<(String, String)> {
        SHARED.lock().unwrap().want.clone().map(|a| (a.details, a.state))
    }

    #[test]
    fn play_hands_the_profile_to_the_game_and_takes_it_back() {
        let a = Account { kind: crate::config::LSB.into(), profile: Profile::Phoenix, ..Default::default() };
        set("In the launcher", "");
        game_state("signing-in"); // a sign-in check, not a launch: no change
        assert_eq!(want(), Some(("In the launcher".into(), "".into())));
        begin_play(&a);
        game_state("updating");
        assert_eq!(want(), Some(("Updating the game".into(), "Phoenix XI".into())));
        game_state("signing-in");
        assert_eq!(want(), Some(("Signing in".into(), "Phoenix XI".into())));
        game_state("running");
        assert_eq!(want(), None);
        end_play();
        assert_eq!(want(), Some(("In the launcher".into(), "".into())));
    }

    #[test]
    fn server_names() {
        let mut a = Account { kind: crate::config::LSB.into(), server: " play.example.net ".into(), ..Default::default() };
        assert_eq!(server_label(&a), "play.example.net");
        a.profile = Profile::Cexi;
        assert_eq!(server_label(&a), "CatsEyeXI");
    }
}
