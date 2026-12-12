# makensis for tools/release_local.sh's Windows installer: Homebrew's (3.13, arm64) dies with
# std::bad_alloc on any script, so Tauri's NSIS step runs Debian's through tools/nsis/makensis.
#   docker build -t xi-launcher-nsis tools/nsis
FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends nsis && rm -rf /var/lib/apt/lists/*
ENTRYPOINT ["makensis"]
