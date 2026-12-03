#!/usr/bin/env python3
"""Read the app target's product location or bundle ID from Xcode JSON."""
import json
import os
import sys

settings_path, field = sys.argv[1:]
with open(settings_path) as source:
    targets = json.load(source)
matches = [target["buildSettings"] for target in targets if target.get("target") == "Treadle"]
if len(matches) != 1:
    raise SystemExit("Expected exactly one Treadle app target in build settings")
settings = matches[0]
if field == "app":
    value = os.path.join(settings["BUILT_PRODUCTS_DIR"], settings["FULL_PRODUCT_NAME"])
elif field == "bundle":
    value = settings["PRODUCT_BUNDLE_IDENTIFIER"]
else:
    raise SystemExit("Unknown build setting field")
if not value or "\n" in value:
    raise SystemExit("Invalid build product setting")
print(value)
