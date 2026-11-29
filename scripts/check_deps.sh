#!/bin/sh
# Enforces constitution principles 1 and 6: allowed crates only, no network or
# process APIs in src/, unsafe only in src/sandbox.rs.
set -eu
cd "$(dirname "$0")/.."

ALLOWED="mclaude-statusbar memchr serde_json itoa serde_core zmij"
fail=0

for crate in $(cargo tree --locked --offline -e normal,build --prefix none | awk '{print $1}' | sort -u); do
    case " $ALLOWED " in
        *" $crate "*) ;;
        *) echo "CRATE NAO PERMITIDO: $crate"; fail=1 ;;
    esac
done

if grep -rnE 'net::|TcpStream|TcpListener|UdpSocket|UnixStream|UnixListener|UnixDatagram|process::Command|Command::new' src/; then
    echo "API PROIBIDA em src/"
    fail=1
fi

# \b excludes the lint names (unsafe_code), because "_" is a word character.
if grep -rlE '\bunsafe\b' src/ | grep -v '^src/sandbox.rs$'; then
    echo "unsafe FORA de src/sandbox.rs"
    fail=1
fi

[ "$fail" -eq 0 ] && echo "check_deps: ok ($(echo "$ALLOWED" | wc -w) crates permitidos)"
exit "$fail"
