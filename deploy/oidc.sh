#!/bin/bash
set -euo pipefail
umask 077
cd /opt/maggot-monitor
file=/opt/maggot-iam/native/config/clients.json
hash=$(sed -n 's/^OIDC_SECRET=//p' service.env | tr -d '\n' | openssl dgst -sha256 -binary | openssl base64 -A | tr '+/' '-_' | tr -d '=')
if jq -e '.status' "$file" >/dev/null; then
 jq -e --arg h "$hash" '.status.secret_hash==$h and .status.redirects==["https://status.shitpool.click/callback"]' "$file" >/dev/null
 exit 0
fi
backup=$(mktemp)
trap 'rm -f "$backup"' EXIT
cp -p "$file" "$backup"
jq --arg h "$hash" '.status={"secret_hash":$h,"redirects":["https://status.shitpool.click/callback"]}' "$file" > "$file.status"
chown --reference="$file" "$file.status"
chmod --reference="$file" "$file.status"
mv -f "$file.status" "$file"
container=maggot-native-identity-1
if docker restart --timeout 5 "$container" && curl -fsS --retry 6 --retry-all-errors --retry-delay 2 --max-time 5 'https://iam.shitpool.click/identity/realms/maggot-iam/.well-known/openid-configuration' | jq -e '.issuer=="https://iam.shitpool.click/identity/realms/maggot-iam"' >/dev/null; then
 echo "OIDC client ready"
else
 cp -p "$backup" "$file"
 docker restart "$container"
 exit 1
fi
