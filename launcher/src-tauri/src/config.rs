//! The launcher's persistent configuration: accounts, paths and the game's settings, kept in
//! <app config dir>/launcher.json. Passwords are not in it; they go to the OS keychain (main.rs).

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// The account kind of a LandSandBoat server (xiloader's protocol): host64 signs in itself. Any
/// other kind belongs to the account provider (provider.rs).
pub const LSB: &str = "lsb";

/// A server the launcher knows by name, with what its client needs beyond a LandSandBoat sign-in.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    /// Any server: the account says where it is.
    #[default]
    None,
    /// Phoenix XI (phoenix-xi.com): the same client as CatsEyeXI, on its own server.
    Phoenix,
    /// CatsEyeXI (catseyexi.com), a LandSandBoat server whose content runs past the retail ids:
    /// host64 --cexi full, with its DATs in the first overlay ("pivot") folder.
    Cexi,
}

impl Profile {
    /// The client CatsEyeXI's content needs (host64 --cexi full, its DATs folder first).
    pub fn cexi_client(self) -> bool {
        matches!(self, Profile::Phoenix | Profile::Cexi)
    }

    /// The server's name, for messages.
    pub fn name(self) -> &'static str {
        match self {
            Profile::None => "The server",
            Profile::Cexi => "CatsEyeXI",
            Profile::Phoenix => "Phoenix XI",
        }
    }
}

/// One thing the launcher can start: a client install, its DAT overlays, and an account to sign in
/// with. Each has its own install so one launcher can keep clients for several servers.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Account {
    pub id: String,
    pub name: String,
    /// `LSB`, or the kind the account provider owns.
    pub kind: String,
    /// Lsb: a server the launcher knows (Profile::Phoenix, Profile::Cexi), or None for any other.
    pub profile: Profile,
    /// The FINAL FANTASY XI folder (with FFXiMain.dll).
    pub game_path: String,
    /// DAT overlay ("pivot") folders (host64 --dats), the first wins. Each is one overlay (ROM and
    /// sound folders) or, as XIPivot's DATs folder, a folder of them (game::overlays).
    pub dats: Vec<String>,
    /// Overlays in those folders of overlays that are turned off, by path.
    pub overlays_off: Vec<String>,
    /// The account name.
    pub login: String,
    /// Lsb: where the game's servers are, the lobby and the sign-in.
    pub server: String,
    /// The provider's second password is in the keychain (`<id>:second`). Older files called it
    /// `sqex_password_saved`.
    #[serde(alias = "sqex_password_saved")]
    pub second_password_saved: bool,
    /// Remember the password in the OS keychain.
    pub save_password: bool,
    /// One is in the keychain. Kept here so showing the account never reads the keychain (each
    /// read can ask the user for access).
    pub password_saved: bool,
    /// The sign-in asks for a one-time password (the provider's, or Lsb's: the server's code).
    pub otp_required: bool,
    /// How the account looks in the launcher: its portrait colour and its wallpaper (an index into
    /// the window's set), both chosen in Settings.
    pub color: String,
    /// The account's portrait, a face in portraits/faces/ (portrait_faces.csv); empty for its
    /// initial on `color`.
    pub portrait: String,
    pub wallpaper: u32,
    /// The account's wallpaper, a file in wallpapers/; empty for its default (Default.jpeg, or
    /// CatsEyeXI.jpeg for a CatsEyeXI account). (`wallpaper` was
    /// an index into the window's first gradients, and is left for older files.)
    pub wallpaper_image: String,
    /// Lsb: LandSandBoat's ports, 0 for xiloader's defaults (54231, 54230, 54001, and the profile
    /// server's 51220 for friends).
    pub auth_port: u16,
    pub data_port: u16,
    pub view_port: u16,
    pub profile_port: u16,
    /// What the provider keeps on its accounts. The launcher holds it and does not read it.
    #[serde(flatten)]
    pub ext: serde_json::Map<String, serde_json::Value>,
}

impl Default for Account {
    fn default() -> Self {
        Account {
            id: String::new(),
            name: String::new(),
            kind: LSB.into(),
            profile: Profile::None,
            game_path: String::new(),
            dats: Vec::new(),
            overlays_off: Vec::new(),
            login: String::new(),
            server: "127.0.0.1".into(),
            second_password_saved: false,
            save_password: true,
            password_saved: false,
            otp_required: false,
            color: String::new(),
            portrait: String::new(),
            wallpaper: 0,
            wallpaper_image: String::new(),
            auth_port: 0,
            data_port: 0,
            view_port: 0,
            profile_port: 0,
            ext: Default::default(),
        }
    }
}

impl Account {
    pub fn is_lsb(&self) -> bool {
        self.kind == LSB
    }
}

/// The game's own settings (what FINAL FANTASY XI's config tool writes), in
/// HKLM\SOFTWARE\PlayOnlineUS\SquareEnix\FinalFantasyXI.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct GameSettings {
    /// 0 full screen, 1 windowed, 2 borderless window, 3 borderless full screen (0034)
    pub window_mode: u32,
    pub window_width: u32, // 0001
    pub window_height: u32, // 0002
    /// 0 x 0 is the window's size
    pub menu_width: u32, // 0037
    pub menu_height: u32, // 0038
    pub background_width: u32, // 0003
    pub background_height: u32, // 0004
    /// 0-6 (0000)
    pub mip_mapping: u32,
    /// 0 high, 1 low, 2 uncompressed (0018)
    pub texture_compression: u32,
    /// 0 compressed, 1 uncompressed (0019)
    pub map_compression: u32,
    /// 0 compressed, 1 uncompressed, 2 high quality (0036)
    pub font: u32,
    /// 0 off, 1 normal, 2 smooth (0011)
    pub environment_animation: u32,
    pub bump_mapping: bool, // 0017
    pub graphics_stabilization: bool, // 0040
    pub hardware_mouse: bool, // 0021
    /// not in Settings: the game plays it through DirectShow, which host64 does not have (ole.c), so
    /// it never shows whatever this says
    pub opening_movie: bool, // 0022
    pub simplified_ccs: bool, // 0023
    pub sound: bool, // 0007
    pub sound_in_background: bool, // 0035
    /// 12-20 (0029)
    pub max_sounds: u32,
    /// the frame rate before it moved to modern.cfg (advanced.rs): copied there once at Play when
    /// modern.cfg has none; 1 is 60 fps, 2 is 30 fps as shipped
    pub fps_divisor: u32,
    /// FFXI_PROBE=gpu: answer the game's occlusion probe from the GPU (the sun's lens flare hides
    /// behind walls) at a cost of a few ms a frame; off, it always reads fully visible
    pub gpu_probe: bool,
}

impl Default for GameSettings {
    fn default() -> Self {
        // a Steam Deck: its whole 1280 x 800 screen, the menus a quarter larger than 1:1 (seven inches
        // across), and a background the size its GPU fills comfortably
        let deck = crate::deck::platform().deck;
        GameSettings {
            window_mode: if deck { 3 } else { 1 },
            window_width: if deck { 1280 } else { 1920 },
            window_height: if deck { 800 } else { 1080 },
            menu_width: if deck { 1024 } else { 960 },
            menu_height: if deck { 640 } else { 540 },
            background_width: if deck { 2048 } else { 4096 },
            background_height: if deck { 2048 } else { 4096 },
            mip_mapping: 6,
            texture_compression: 1,
            map_compression: 1,
            font: 0,
            environment_animation: 1,
            bump_mapping: true,
            graphics_stabilization: false,
            hardware_mouse: false,
            opening_movie: true,
            simplified_ccs: false,
            sound: true,
            sound_in_background: true,
            max_sounds: 12,
            fps_divisor: 1,
            gpu_probe: false,
        }
    }
}

impl GameSettings {
    /// The settings as a REGEDIT4 file for host64 --reg-final (loaded after the game's own saves).
    pub fn to_reg(&self) -> String {
        let b = |v: bool| v as u32;
        let values: [(&str, u32); 20] = [
            ("0000", self.mip_mapping.min(6)),
            ("0001", self.window_width),
            ("0002", self.window_height),
            ("0003", self.background_width),
            ("0004", self.background_height),
            ("0007", b(self.sound)),
            ("0011", self.environment_animation.min(2)),
            ("0017", b(self.bump_mapping)),
            ("0018", self.texture_compression.min(2)),
            ("0019", self.map_compression.min(1)),
            ("0021", b(self.hardware_mouse)),
            ("0022", b(self.opening_movie)),
            ("0023", b(self.simplified_ccs)),
            ("0029", self.max_sounds.clamp(12, 20)),
            ("0034", self.window_mode.min(3)),
            ("0035", b(self.sound_in_background)),
            ("0036", self.font.min(2)),
            ("0037", self.menu_width),
            ("0038", self.menu_height),
            ("0040", b(self.graphics_stabilization)),
        ];
        let mut s = String::from("REGEDIT4\r\n\r\n[HKEY_LOCAL_MACHINE\\SOFTWARE\\PlayOnlineUS\\SquareEnix\\FinalFantasyXI]\r\n");
        for (name, v) in values {
            s += &format!("\"{name}\"=dword:{v:08x}\r\n");
        }
        s
    }
}

/// A copy of the game the launcher keeps track of (the phone's Game tab): where it came from and
/// where it is. An account plays one by its folder (Account::game_path). The launcher made those
/// it `owns` (under installs::installs_dir(), or Square Enix's at gamefiles::default_root()) and
/// may delete them; one it was only pointed at it only forgets.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Install {
    pub id: String,
    pub name: String,
    /// "squareenix" (downloaded from Square Enix, kept up to date from PlayOnline), "mirror" (a URL),
    /// "device" (copied from a folder picked on the phone, an SD card or a USB drive), "folder" (used
    /// where it is)
    pub source: String,
    /// The mirror's URL; the picked folder's name
    pub origin: String,
    /// The FINAL FANTASY XI folder, with FFXiMain.dll
    pub path: String,
    pub owned: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct LauncherConfig {
    /// host64; empty: the one bundled with the launcher.
    pub host_program: String,
    /// The base registry export; empty: the bundled ffxi.reg.
    pub base_registry: String,
    /// The graphics back end host64 draws with (gfx.rs, --gfx); empty: the client's own pick.
    pub gfx: String,
    pub accounts: Vec<Account>,
    /// The game's copies on this device (the phone's Game tab); the desktop keeps none
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub installs: Vec<Install>,
    pub last_account: String,
    pub game: GameSettings,
    /// Older files kept one install and one overlay list for every account; load() hands them to
    /// the accounts that have none and drops them.
    #[serde(skip_serializing)]
    game_path: String,
    #[serde(skip_serializing)]
    dats: Vec<String>,
}

pub fn path(config_dir: &Path) -> PathBuf {
    config_dir.join("launcher.json")
}

pub fn load(config_dir: &Path) -> LauncherConfig {
    let mut cfg: LauncherConfig = fs::read_to_string(path(config_dir))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let (game_path, dats) = (std::mem::take(&mut cfg.game_path), std::mem::take(&mut cfg.dats));
    for a in cfg.accounts.iter_mut() {
        if a.game_path.is_empty() {
            a.game_path = game_path.clone();
        }
        if a.dats.is_empty() {
            a.dats = dats.clone();
        }
    }
    // iOS: the app's own folder moves (a new path each time the app is installed again, as Sideloadly
    // does every week): a path that was in it is put in today's
    if cfg!(target_os = "ios") {
        if let Ok(home) = std::env::var("HOME") {
            let fix = |p: &mut String| *p = rehome(p, &home);
            for a in cfg.accounts.iter_mut() {
                fix(&mut a.game_path);
                a.dats.iter_mut().for_each(fix);
            }
            for i in cfg.installs.iter_mut() {
                fix(&mut i.path);
            }
        }
    }
    cfg
}

/// `path` in the app container `home` when it was in an earlier one of the same app
/// (…/Containers/Data/Application/<UUID>/…), else as it is.
pub fn rehome(path: &str, home: &str) -> String {
    const MARK: &str = "/Containers/Data/Application/";
    let (Some(at), Some(home_at)) = (path.find(MARK), home.find(MARK)) else { return path.to_string() };
    let rest = &path[at + MARK.len()..];
    let Some(slash) = rest.find('/') else { return path.to_string() };
    let home_root = &home[home_at + MARK.len()..];
    let home_uuid = home_root.split('/').next().unwrap_or_default();
    if rest[..slash] == *home_uuid {
        return path.to_string();
    }
    format!("{}{}", home.trim_end_matches('/'), &rest[slash..])
}

pub fn save(config_dir: &Path, cfg: &LauncherConfig) -> Result<(), String> {
    fs::create_dir_all(config_dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    let tmp = config_dir.join("launcher.json.tmp");
    fs::write(&tmp, text).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path(config_dir)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod rehome_tests {
    #[test]
    fn moves_into_todays_container() {
        let home = "/private/var/mobile/Containers/Data/Application/NEW-UUID";
        assert_eq!(
            super::rehome("/private/var/mobile/Containers/Data/Application/OLD-UUID/Documents/FINAL FANTASY XI", home),
            "/private/var/mobile/Containers/Data/Application/NEW-UUID/Documents/FINAL FANTASY XI"
        );
        assert_eq!(super::rehome("/var/mobile/Containers/Data/Application/NEW-UUID/x", home), "/var/mobile/Containers/Data/Application/NEW-UUID/x");
        assert_eq!(super::rehome("/Users/me/FINAL FANTASY XI", home), "/Users/me/FINAL FANTASY XI");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_providers_fields_survive_a_round_trip() {
        let text = r#"{"id":"a","kind":"x","login":"ABCD1234","sqex_password_saved":true,"server_override":"10.0.0.5"}"#;
        let a: Account = serde_json::from_str(text).unwrap();
        assert!(!a.is_lsb());
        assert!(a.second_password_saved);
        assert_eq!(a.ext["server_override"], "10.0.0.5");
        let back = serde_json::to_value(&a).unwrap();
        assert_eq!(back["server_override"], "10.0.0.5");
    }
}
