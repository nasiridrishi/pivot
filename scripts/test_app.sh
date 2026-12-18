#!/bin/bash
# Tests app/.
set -euo pipefail
cd "$(dirname "$0")/.."

# The Command Line Tools find the test macros by themselves only some of the time.
plugins=$(xcode-select -p)/usr/lib/swift/host/plugins/testing
swift test --package-path app -Xswiftc -plugin-path -Xswiftc "$plugins"
