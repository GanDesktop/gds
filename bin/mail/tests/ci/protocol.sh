#!/usr/bin/env bash
set -euo pipefail

if (( $# > 1 )); then
    echo "Usage: $0 [gds-mail_…_amd64.deb]" >&2
    exit 2
fi
ci_dir=$(cd -- "$(dirname -- "$0")" && pwd)
root=$(cd -- "$ci_dir/../../../.." && pwd)
context=$(mktemp -d)
trap 'rm -rf -- "$context"' EXIT
cp -- "$root/examples/mail-reader/transport/local_demo.py" "$context"

stage=protocols
client=()
if (( $# == 1 )); then
    cp -- "$1" "$context/client.deb"
    stage=packaged
    client=(-- /usr/bin/gds-mail)
fi
docker build --platform linux/amd64 --target "$stage" --iidfile "$context/image-id" \
    --file "$ci_dir/Protocol.Containerfile" "$context"

# No forwarded ports, mounted home, external network, or writable checkout.
docker run --rm --init --platform linux/amd64 --network none --user 65534:65534 \
    --env HOME=/tmp --env PYTHONDONTWRITEBYTECODE=1 \
    --mount "type=bind,source=$root,target=/source,readonly" --workdir /source \
    "$(cat "$context/image-id")" bash -euc '
        python3 --version
        java -version
        maddy version
        openssl version
        if (( $# )); then
            dpkg-query -W gds-mail
            python3 -B bin/mail/tests/imap_id.py /usr/bin/gds-mail
            python3 -B bin/mail/tests/special_folders.py /usr/bin/gds-mail
            python3 -B bin/mail/tests/gmail_archive.py /usr/bin/gds-mail
        fi
        python3 -B -m unittest discover -s bin/mail/src/features/transport -p "test_*.py" -v
        exec bash examples/mail-reader/transport/local-demo.sh --check "$@"
    ' protocol "${client[@]}"
