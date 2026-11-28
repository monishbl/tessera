#!/usr/bin/env python3
"""qa.sh's config edits: cfg.py CONFIG KEY=JSON… (dotted keys), or
cfg.py CONFIG --ai PORT (the canned model, seed/mock-ai.py, as the chosen one).
Written whole and renamed, so the shell never reads half a file."""
import json
import os
import sys

path, *args = sys.argv[1:]
c = json.load(open(path))
if args[:1] == ["--ai"]:
    port = args[1]
    endpoint = f"http://127.0.0.1:{port}/v1"
    model = {"id": "atlas-8b", "name": "Atlas 8B", "provider": "custom", "endpoint": endpoint,
             "project": "", "location": "", "auth": "none", "thinking": False, "maxTokens": 0, "vision": True}
    model["key"] = "|".join(["custom", "atlas-8b", endpoint, "none", "", ""]).replace(":", "%3A").replace("/", "%2F")
    ai = c.setdefault("ai", {})
    ai.update(models=[json.dumps(model)], model=model["key"])
    args = []
for p in args:
    k, _, v = p.partition("=")
    *parents, last = k.split(".")
    d = c
    for part in parents:
        d = d.setdefault(part, {})
    d[last] = json.loads(v)
tmp = path + ".qa-tmp"
json.dump(c, open(tmp, "w"), indent=4)
os.replace(tmp, path)
