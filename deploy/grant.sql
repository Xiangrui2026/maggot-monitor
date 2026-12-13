BEGIN;
CREATE SCHEMA IF NOT EXISTS monitor;
REVOKE ALL ON SCHEMA monitor FROM PUBLIC;
CREATE OR REPLACE FUNCTION monitor.allowed(who text) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT EXISTS (
   SELECT 1 FROM public.identity_links l
   JOIN public.principals p ON p.id=l.principal_id
   JOIN public.subject_attributes a ON a.principal_id=p.id
   JOIN public.attribute_definitions d USING(app_id,source,key)
   WHERE l.issuer='https://iam.shitpool.click/identity/realms/maggot-iam'
     AND l.subject=who AND p.enabled AND p.kind='user'
     AND a.app_id='status' AND a.source='subject' AND a.key='status-admin'
     AND d.value_type='boolean' AND a.value='true'::jsonb
 );
$$;
REVOKE ALL ON FUNCTION monitor.allowed(text) FROM PUBLIC;
GRANT USAGE ON SCHEMA monitor TO monitor_read;
GRANT EXECUTE ON FUNCTION monitor.allowed(text) TO monitor_read;
COMMIT;
