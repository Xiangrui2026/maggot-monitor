"""Use a delegated monitoring token to manage checks, without admin session cookies."""
import argparse
import json
import os
import sys
import urllib.error
import urllib.request
from urllib.parse import quote


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def main():
    parser = argparse.ArgumentParser(description="Maggot Monitor service registry")
    actions = parser.add_subparsers(dest="action", required=True)
    actions.add_parser("list")
    add = actions.add_parser("add")
    add.add_argument("name")
    probe = add.add_mutually_exclusive_group(required=True)
    probe.add_argument("--http", metavar="URL")
    probe.add_argument("--tcp", metavar="HOST:PORT")
    probe.add_argument("--database", action="store_true")
    actions.add_parser("delete").add_argument("id")
    args = parser.parse_args()
    token = os.environ.get("MAGGOT_MONITOR_TOKEN")
    if not token:
        parser.error("MAGGOT_MONITOR_TOKEN is required")
    url = "https://status.shitpool.click/api/checks"
    method = "GET"
    data = None
    if args.action == "add":
        method = "POST"
        if args.http:
            spec = {"kind": "http", "url": args.http}
        elif args.tcp:
            spec = {"kind": "tcp", "address": args.tcp}
        elif args.database:
            spec = {"kind": "database"}
        else:
            parser.error("empty target")
        data = json.dumps({"name": args.name, **spec}).encode()
    elif args.action == "delete":
        if not args.id or args.id in (".",".."):
            parser.error("invalid id")
        method = "DELETE"
        url += "/" + quote(args.id, safe="")
    headers = {"Authorization": "Bearer " + token, "Content-Type": "application/json"}
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.build_opener(NoRedirect()).open(req, timeout=12) as response:
            body = response.read()
            print(json.dumps(json.loads(body) if body else {"deleted": args.id}, ensure_ascii=False))
    except urllib.error.HTTPError as exc:
        sys.exit(f"Monitor returned HTTP {exc.code}")
    except urllib.error.URLError:
        sys.exit("Monitor unavailable")


if __name__ == "__main__":
    main()
