#!/bin/zsh
# Local DeepSeek Studio. Keep the key out of files and argv.
emulate -L zsh
set -eu
umask 077
cd "${0:A:h:h}"
if (( $# > 0 )); then
    print -u2 'Usage: zsh scripts/studio.zsh'
    exit 2
fi

cargo build --locked -p x-studio
cli="${CARGO_TARGET_DIR:-target}/debug/x-studio"
profile=profiles/deepseek.json
secret=${DEEPSEEK_API_KEY:-}
if [[ -z "$secret" ]]; then
    if [[ ! -t 0 ]]; then
        print -u2 "Set DEEPSEEK_API_KEY or run in an interactive terminal."
        exit 2
    fi
    read -rs 'secret?DeepSeek API Key (hidden): '
    print -u2
fi
if [[ -z "$secret" || "$secret" == *[[:space:]]* ]]; then
    print -u2 'Expected a nonempty API key without whitespace.'
    exit 2
fi
mkdir -p .runs
X_KERNEL_API_KEY="$secret" exec "$cli" "$profile" .runs/studio-deepseek
