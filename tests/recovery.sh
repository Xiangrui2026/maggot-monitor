#!/bin/bash
# Exercise cold-start recovery without a Docker daemon, the network or root.
set -euo pipefail
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
mkdir -p "$tmp"/{releases.git,stats}
printf '%040d\n' 1 > "$tmp/current"
touch "$tmp"/stats/{rx,tx}_bytes
echo 'echo ingress >> events' > "$tmp/ingress.sh"
sed 's|^cd /opt/maggot-monitor$|cd "$test_root"|' deploy/promote.sh > "$tmp/promote.sh"
grep -q '^cd "\$test_root"$' "$tmp/promote.sh"
export test_root=$tmp
export MONITOR_NET_STATS="$tmp/stats"

# Override just the system interfaces used by the local recovery path.
cat > "$tmp/tools.sh" <<'STUBS'
flock() { :; }
install() { mkdir -p "${!#}"; }
timeout() { echo offline >> events; return 42; }
docker() {
  case "$*" in
    "image inspect "*) return 0 ;;
    inspect*"State.Error"*) echo 'error mounting at "/host/network"' ;;
    inspect*) echo "$state:maggot-monitor:$(cat current)" ;;
    compose*" up "*)
      [[ $REVISION == "$(cat current)" ]] || return 10
      if [[ $MONITOR_NET_STATS == ./empty ]]; then
        echo degraded >> events
      else
        echo start >> events
        if [[ $scenario == denied ]]; then return 1; fi
      fi ;;
    compose*" exec "*) echo checked >> events ;;
    *) echo "Unexpected docker call $*" >&2; return 11 ;;
  esac
}
STUBS

run() {
  local code=0
  : > "$tmp/events"
  BASH_ENV="$tmp/tools.sh" scenario="$1" state="$2" bash "$tmp/promote.sh" || code=$?
  [[ $code == 42 && $(paste -sd' ' "$tmp/events") == "$3" ]] || {
    echo "$1: exit $code" >&2
    cat "$tmp/events" >&2
    exit 1
  }
}
run warm running:healthy 'ingress offline'
run cold exited:unhealthy 'start checked ingress offline'
run denied exited:unhealthy 'start degraded checked ingress offline'
MONITOR_NET_STATS="$tmp/absent" run missing exited:unhealthy 'degraded checked ingress offline'
run late running:healthy 'start checked ingress offline'
run stable running:healthy 'ingress offline'
echo "Local recovery and optional network metrics passed"
