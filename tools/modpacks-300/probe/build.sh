#!/usr/bin/env bash
# build.sh <folder>: with the JDK 21 of the machine. The probe also has to enter in a Java 8.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
bin="${JAVA_HOME_21_X64:+$JAVA_HOME_21_X64/bin/}"
mkdir -p "$1/probe" "$1/attach"
"${bin}javac" -nowarn -Xlint:-options --release 8 -d "$1/probe" "$here/Probe.java"
"${bin}javac" -nowarn -d "$1/attach" "$here/Attach.java"
printf 'Agent-Class: Probe\nPremain-Class: Probe\n' > "$1/manifest"
"${bin}jar" cfm "$1/probe.jar" "$1/manifest" -C "$1/probe" .
