#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Print the Galaxy admin API key from planemo's generated config.

Planemo writes galaxy.yml as JSON ({"galaxy": {"master_api_key": ...}}) but
older/newer variants use YAML/INI-style lines; both shapes are handled. Used
by run_local.sh; exits non-zero (loudly) when no key is present.
"""

import json
import re
import sys
from pathlib import Path

text = Path(sys.argv[1]).read_text()
key = ""
try:
    galaxy = json.loads(text)["galaxy"]
    key = galaxy.get("master_api_key") or galaxy.get("bootstrap_admin_api_key") or ""
except (ValueError, KeyError):
    m = re.search(
        r'(?:master|bootstrap_admin)_api_key["\']?\s*[:=]\s*["\']?([0-9A-Za-z]+)', text
    )
    key = m.group(1) if m else ""
if not key:
    sys.exit("no admin api key found in " + sys.argv[1])
print(key)
