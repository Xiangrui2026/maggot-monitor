-- CI-only fixture in a disposable database.
CREATE ROLE monitor_read;
CREATE TABLE principals(id int, kind text, enabled boolean);
CREATE TABLE identity_links(principal_id int, issuer text, subject text);
CREATE TABLE attribute_definitions(app_id text, source text, key text, value_type text);
CREATE TABLE subject_attributes(principal_id int, app_id text, source text, key text, value jsonb);
CREATE TABLE native_users(sub text,enabled boolean);
CREATE TABLE native_sessions(sub text,sid uuid,acr text,deadline bigint);
INSERT INTO principals VALUES(1,'user',true);
INSERT INTO identity_links VALUES(1,'https://iam.shitpool.click/identity/realms/maggot-iam','example');
INSERT INTO attribute_definitions VALUES('status','subject','status-admin','boolean');
INSERT INTO native_users VALUES('example',true);
INSERT INTO native_sessions VALUES('example','00000000-0000-0000-0000-000000000000','2',extract(epoch from now())+3600);
\ir grant.sql
\ir session.sql
DO $$
BEGIN
 ASSERT NOT monitor.allowed('example');
 INSERT INTO subject_attributes VALUES(1,'status','subject','status-admin','false');
 ASSERT NOT monitor.allowed('example');
 UPDATE subject_attributes SET value='"true"';
 ASSERT NOT monitor.allowed('example');
 UPDATE subject_attributes SET value='true';
 ASSERT monitor.allowed('example');
 ASSERT NOT monitor.allowed('other');
 UPDATE principals SET enabled=false;
 ASSERT NOT monitor.allowed('example');
 UPDATE principals SET enabled=true;
 UPDATE subject_attributes SET app_id='other';
 ASSERT NOT monitor.allowed('example');
 ASSERT monitor.active('example','00000000-0000-0000-0000-000000000000');
 UPDATE native_sessions SET acr='1';
 ASSERT NOT monitor.active('example','00000000-0000-0000-0000-000000000000');
 UPDATE native_sessions SET acr='2', deadline=0;
 ASSERT NOT monitor.active('example','00000000-0000-0000-0000-000000000000');
 ASSERT NOT has_table_privilege('monitor_read','native_sessions','SELECT');
END;
$$;
UPDATE subject_attributes SET app_id='status';
UPDATE native_sessions SET deadline=extract(epoch from now())+3600;
