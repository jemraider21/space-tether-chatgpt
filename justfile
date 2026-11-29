set positional-arguments

# Install the native binaries, desktop entries and user services.
install prefix=(env("HOME") / ".local") profile="release":
    #!/usr/bin/env bash
    set -eu
    case "$2" in
      release) opts=(--release);;
      debug) opts=();;
      *) echo "Expected release or debug" >&2; exit 2;;
    esac
    cargo build --workspace --locked "${opts[@]}"
    for binary in tether space-tether-app space-tether-applet space-tether-watch space-tether-crash; do
      install -Dm755 "${CARGO_TARGET_DIR:-target}/$2/$binary" "$1/bin/$binary"
    done
    install -d "$1/share/applications" "$1/share/metainfo" "$1/share/systemd/user"
    install -m644 data/*.desktop "$1/share/applications/"
    install -m644 data/*.metainfo.xml "$1/share/metainfo/"
    for unit in systemd/*; do
      dest="$1/share/systemd/user/${unit##*/}"
      install -m644 "$unit" "$dest"
      if [[ $unit == *.service ]]; then
        python3 - "$dest" "$1/bin" <<'PY'
    import re, sys
    from pathlib import Path
    unit, binaries = Path(sys.argv[1]), Path(sys.argv[2]).resolve()
    def absolute(match):
        binary = str(binaries / match[1]).replace('\\', '\\\\').replace('"', '\\"').replace('%', '%%')
        return f'ExecStart="{binary}"'
    unit.write_text(re.sub(r'^ExecStart=(\S+)', absolute, unit.read_text(), flags=re.MULTILINE))
    PY
      fi
    done
