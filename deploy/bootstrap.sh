#!/bin/bash
# One-time, local to the IAM host. Never run on routine releases.
set -euo pipefail
umask 077
cd /opt/maggot-monitor
db() { docker exec -i maggot-iam-postgres-1 psql -XqAt -v ON_ERROR_STOP=1 -U maggot_postgres -d "$1"; }
test ! -e service.env
admin=$(db native_identity <<<"select sub from native_users where username='iam-admin' and enabled")
[[ $admin =~ ^[a-zA-Z0-9_-]{1,128}$ ]]
pass=$(openssl rand -hex 32)
secret=$(openssl rand -hex 32)
printf 'IAM_DB=postgres://monitor_read:%s@maggot-iam-postgres-1/maggot_iam?sslmode=disable\nIDENTITY_DB=postgres://monitor_read:%s@maggot-iam-postgres-1/native_identity?sslmode=disable\nOIDC_SECRET=%s\n' "$pass" "$pass" "$secret" > service.env.new
db maggot_iam <<SQL
BEGIN;
CREATE ROLE monitor_read LOGIN PASSWORD '$pass' CONNECTION LIMIT 6;
ALTER ROLE monitor_read SET statement_timeout = '2s';
GRANT CONNECT ON DATABASE maggot_iam,native_identity TO monitor_read;
INSERT INTO applications(id,name) VALUES ('status','Maggot Monitor');
INSERT INTO scope_types VALUES ('status','application'),('status','organization');
INSERT INTO attribute_definitions VALUES ('status','subject','status-admin','boolean');
INSERT INTO subject_attributes(app_id,key,principal_id,value) VALUES
 ('status','status-admin',(SELECT principal_id FROM identity_links JOIN principals ON id=principal_id
 WHERE issuer='https://iam.shitpool.click/identity/realms/maggot-iam' AND subject='$admin' AND kind='user' AND enabled),'true'::jsonb);
INSERT INTO audit_events(actor_issuer,actor_subject,action,details)
 SELECT 'local:deployment','maggot-monitor',event,info FROM (VALUES
 ('register_application','{"appId":"status","name":"Maggot Monitor"}'::jsonb),
 ('put_attribute','{"appId":"status","source":"subject","key":"status-admin","valueType":"boolean"}'::jsonb),
 ('put_subject_attribute',jsonb_build_object('appId','status','principalId',(SELECT principal_id FROM subject_attributes WHERE app_id='status' AND key='status-admin'),'key','status-admin','value',true))
 ) AS changes(event,info);
COMMIT;
SQL
mv service.env.new service.env
db maggot_iam < grant.sql
db native_identity < session.sql
db maggot_iam <<<"SELECT 'iam-admin status-admin = ' || monitor.allowed('$admin')"
