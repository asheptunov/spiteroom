#!/usr/bin/env bash

resolve_python() {
	local min_major="${1:-3}" min_minor="${2:-8}" candidate
	for candidate in python3.13 python3.12 python3.11 python3.10 python3.9 python3.8 python3 /usr/bin/python3 python; do
		if command -v "$candidate" >/dev/null 2>&1 &&
			python_satisfies "$candidate" "$min_major" "$min_minor"; then
			command -v "$candidate"
			return 0
		fi
	done
	return 1
}

python_satisfies() {
	local candidate="$1" min_major="$2" min_minor="$3"
	"$candidate" -c 'import sys; sys.exit(0 if sys.version_info >= (int(sys.argv[1]), int(sys.argv[2])) else 1)' \
		"$min_major" "$min_minor" 2>/dev/null
}
