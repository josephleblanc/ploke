#!/bin/bash
# ash.sh <out.jsonl> : ash with vectors, 8 to 17 minutes for each version.
bash "$(dirname "$0")/run.sh" actions time ash 1 "$1"
