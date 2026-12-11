#!/usr/bin/env bash
set -euo pipefail

if (( $# > 1 )); then
    echo "Usage: $0 [gds-mail_…_amd64.deb]" >&2
    exit 2
fi
ci_dir=$(cd -- "$(dirname -- "$0")" && pwd)
root=$(cd -- "$ci_dir/../../../.." && pwd)
source_tree=${GDS_MAIL_CI_SOURCE:-$root}
context=$(mktemp -d)
trap 'rm -rf -- "$context"' EXIT
cp -- "$source_tree/examples/mail-reader/transport/local_demo.py" "$context"

stage=protocols
client=()
build_args=()
run_args=()
if (( $# == 1 )); then
    if [[ -n $(git -C "$source_tree" status --porcelain --untracked-files=normal) ]]; then
        echo 'Choose a clean source checkout for native package verification (GDS_MAIL_CI_SOURCE).' >&2
        exit 1
    fi
    revision=$(git -C "$source_tree" rev-parse HEAD)
    cp -- "$1" "$context/client.deb"
    stage=packaged
    client=(-- /usr/bin/gds-mail)
    evidence=${GDS_MAIL_CI_EVIDENCE:-$root/target/mail-ci-evidence}
    # The unprivileged container writes screenshots here; the caller owns
    # both directories so it can remove the temporary tree after copying it.
    mkdir -p -- "$evidence" "$context/evidence/gmail-https"
    chmod 0777 "$context/evidence" "$context/evidence/gmail-https"
    run_args=(--mount "type=bind,source=$context/client.deb,target=/candidate.deb,readonly"
              --mount "type=bind,source=$ci_dir,target=/mail-ci,readonly"
              --mount "type=bind,source=$context/evidence,target=/evidence"
              --env "MAIL_TEST_REVISION=$revision")
    if [[ -n ${GDS_MAIL_CI_DESKTOP_BASE:-} ]]; then
        build_args+=(--build-arg "DESKTOP_BASE=$GDS_MAIL_CI_DESKTOP_BASE")
    fi
fi
docker build --platform linux/amd64 --target "$stage" "${build_args[@]}" --iidfile "$context/image-id" \
    --file "$ci_dir/Protocol.Containerfile" "$context"

# No forwarded ports, mounted home, external network, or writable checkout.
status=0
docker run --rm --init --platform linux/amd64 --network none --user 65534:65534 \
    --env HOME=/tmp --env PYTHONDONTWRITEBYTECODE=1 \
    --mount "type=bind,source=$source_tree,target=/source,readonly" --workdir /source "${run_args[@]}" \
    "$(cat "$context/image-id")" bash -euc '
        python3 --version
        java -version
        maddy version
        openssl version
        if (( $# )); then
            dpkg-query -W gds-mail
            PYTHONPATH=/source/bin/mail/tests/release dbus-run-session -- python3 -B /mail-ci/packaged_reader.py
            python3 -B bin/mail/tests/imap_id.py /usr/bin/gds-mail
            python3 -B bin/mail/tests/special_folders.py /usr/bin/gds-mail
            python3 -B bin/mail/tests/gmail_archive.py /usr/bin/gds-mail
            python3 -B bin/mail/tests/outbox.py /usr/bin/gds-mail
            python3 -B bin/mail/tests/outbox_observe.py /usr/bin/gds-mail
            GDS_MAIL_ATSPI_LAUNCHER=/usr/libexec/at-spi-bus-launcher \
                GDS_MAIL_TEST_ARTIFACT_DIR=/evidence/gmail-https \
                python3 -B bin/mail/tests/gmail_https_gui.py /usr/bin/gds-mail
            python3 -B bin/mail/tests/diagnostics.py /usr/bin/gds-mail
            python3 -B bin/mail/tests/provider_delivery_fixture.py /usr/bin/gds-mail
            GRAPH_NO_GUI=1 python3 -B bin/mail/tests/graph.py /usr/bin/gds-mail
            EWS_NO_GUI=1 python3 -B bin/mail/tests/ews.py /usr/bin/gds-mail
        fi
        python3 -B -m unittest discover -s bin/mail/src/features/transport -p "test_*.py" -v
        python3 -B bin/mail/src/features/transport/outbox/test_gmail.py
        exec bash examples/mail-reader/transport/local-demo.sh --check "$@"
    ' protocol "${client[@]}" || status=$?
if (( $# )); then
    cp -R -- "$context/evidence/." "$evidence/"
fi
exit "$status"
