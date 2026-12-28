#!/bin/bash
set -euo pipefail
cd /opt/maggot-monitor
umask 077
exec 9>deploy.lock
flock -n 9 || exit 0
previous=$(cat current 2>/dev/null || true)
compose=(docker compose -p maggot-monitor)
container=maggot-monitor-monitor-1
install -d -m 0755 empty
install -d -m 0700 -o 65532 -g 65532 data

net_stats=${MONITOR_NET_STATS:-/sys/class/net/eth0/statistics}
counters_present() {
  [[ -r $net_stats/rx_bytes && -r $net_stats/tx_bytes ]]
}

start_monitor() {
  local -x REVISION=$1
  shift
  local -x MONITOR_NET_STATS=$net_stats
  local up=("${compose[@]}" up --wait --wait-timeout 35 -d --pull never "$@" monitor)
  if counters_present; then
    # Retry a late interface once. Never loop on a rejected bind.
    rm -f network-pending
  else
    touch network-pending
    echo "Network counters unavailable, starting without traffic metrics" >&2
    MONITOR_NET_STATS=./empty
  fi
  if ! "${up[@]}"; then
    local reason
    reason=$(docker inspect -f '{{.State.Error}}' "$container" 2>/dev/null || true)
    [[ $MONITOR_NET_STATS != ./empty && $reason == *"/host/network"* ]] || return 1
    echo "Network statistics bind failed, retrying without traffic metrics" >&2
    MONITOR_NET_STATS=./empty "${up[@]}" || return 1
  fi
  "${compose[@]}" exec -T monitor /monitor --check
}

# Repair the last known good release and HTTPS route even when GitHub is offline.
ready=false
if [[ $previous =~ ^[0-9a-f]{40}$ ]]; then
  state=$(docker inspect -f '{{.State.Status}}:{{if .State.Health}}{{.State.Health.Status}}{{end}}:{{.Config.Image}}' "$container" 2>/dev/null || true)
  if [[ $state == "running:healthy:maggot-monitor:$previous" ]]; then
    ready=true
    if [[ -f network-pending ]] && counters_present; then
      start_monitor "$previous" || ready=false
    fi
  elif docker image inspect "maggot-monitor:$previous" >/dev/null 2>&1; then
    args=()
    if [[ $state == running:unhealthy:* ]]; then args=(--force-recreate); fi
    if start_monitor "$previous" "${args[@]}"; then ready=true; fi
  fi
  if [[ $ready == true ]]; then
    bash ingress.sh || echo "Ingress unavailable, will retry after release check" >&2
  fi
fi

export GIT_SSH_COMMAND='ssh -o BatchMode=yes -o ConnectTimeout=10 -i /opt/maggot-monitor/github -o UserKnownHostsFile=/opt/maggot-monitor/known_hosts -o StrictHostKeyChecking=yes'
test -d releases.git || git init --bare -q releases.git
repo=(git --git-dir=releases.git)
timeout 45s "${repo[@]}" fetch --quiet --depth=1 git@github.com:Xiangrui2026/maggot-monitor.git refs/heads/production
commit=$("${repo[@]}" rev-parse FETCH_HEAD)
export REVISION
REVISION=$("${repo[@]}" show "$commit:revision")
[[ $REVISION =~ ^[0-9a-f]{40}$ ]]
if [[ $previous == "$REVISION" && $ready == true ]]; then exit 0; fi
work=$(mktemp -d)
trap 'rm -f "$work/monitor" "$work/checks.json"; rmdir "$work"' EXIT
for file in monitor checks.json; do
  "${repo[@]}" show "$commit:$file" > "$work/$file"
done
chmod 555 "$work/monitor"
chmod 444 "$work/checks.json"
tar -C "$work" -cf - monitor checks.json | docker import - "maggot-monitor:$REVISION"
if ! start_monitor "$REVISION"; then
  if [[ $previous =~ ^[0-9a-f]{40}$ && $previous != "$REVISION" ]]; then
    start_monitor "$previous"
  fi
  exit 1
fi
if [[ $previous == "$REVISION" ]]; then exit 0; fi
old=$(cat previous 2>/dev/null || true)
echo "$previous" > previous
echo "$REVISION" > current.new
mv current.new current
if [[ $old =~ ^[0-9a-f]{40}$ && $old != "$previous" && $old != "$REVISION" ]]; then
  docker image rm "maggot-monitor:$old" || true
fi
echo "Deployed $REVISION"
