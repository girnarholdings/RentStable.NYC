#!/usr/bin/env bash
set -euo pipefail

# Girnar fleet contention guard: exit 75 (EX_TEMPFAIL) if another publish is in flight.
exec 9>/tmp/nyc-rs-publish.lock
if ! flock -n 9; then
  echo "[publish-pages] lock /tmp/nyc-rs-publish.lock busy; exiting 75" >&2
  exit 75
fi

export PATH="/home/kt/bin:/home/kt/.local/bin:/usr/local/bin:/usr/bin:/bin:${PATH:-}"

REPO_DIR="/home/kt/projects/nyc-rs-index"
cd "$REPO_DIR"

if [[ -r /home/kt/.config/girnar/domains.env ]]; then
  set -a
  # shellcheck disable=SC1091
  source /home/kt/.config/girnar/domains.env
  set +a
else
  echo "[publish-pages] missing /home/kt/.config/girnar/domains.env" >&2
  exit 1
fi

echo "[publish-pages] deploying web/ + functions/ to Cloudflare Pages (nyc-rs-index)..."
/home/kt/bin/wrangler pages deploy web --project-name nyc-rs-index --branch main --commit-dirty=true

echo "[publish-pages] purging Cloudflare zone cache for rentstable.nyc..."
/home/kt/bin/domainctl cf purge rentstable.nyc

echo "[publish-pages] done."
