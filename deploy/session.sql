BEGIN;
CREATE SCHEMA IF NOT EXISTS monitor;
REVOKE ALL ON SCHEMA monitor FROM PUBLIC;
CREATE OR REPLACE FUNCTION monitor.active(who text, session_id text) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT EXISTS (SELECT 1 FROM public.native_sessions s JOIN public.native_users u USING(sub)
   WHERE s.sid::text=session_id AND s.sub=who AND s.acr='2' AND u.enabled
     AND s.deadline>extract(epoch FROM now()));
$$;
REVOKE ALL ON FUNCTION monitor.active(text,text) FROM PUBLIC;
GRANT USAGE ON SCHEMA monitor TO monitor_read;
GRANT EXECUTE ON FUNCTION monitor.active(text,text) TO monitor_read;
COMMIT;
