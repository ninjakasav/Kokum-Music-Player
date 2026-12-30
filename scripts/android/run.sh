#!/usr/bin/env bash
# Runs a test program in the emulator or on the phone. Cargo calls it: run.sh LIBMPV_FOLDER PROGRAM ARGUMENTS
set -euo pipefail

libs=$1 program=$2
shift 2
away=/data/local/tmp/kokum
name=$(basename "$program")

adb shell mkdir -p "$away/lib" "$away/tmp"
adb push -q --sync "$libs"/*.so "$away/lib/" >/dev/null
adb push -q "$program" "$away/$name" >/dev/null
status=0
adb shell "cd $away && LD_LIBRARY_PATH=$away/lib TMPDIR=$away/tmp HOME=$away/tmp ./$name $*" || status=$?
adb shell rm -f "$away/$name"
exit "$status"
