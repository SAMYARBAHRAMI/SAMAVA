#!/bin/sh
# Samava Android JVM unit tests — no emulator, no downloads.
#
# Compiles the pure-logic main sources (FxMath, Models, LibraryLogic,
# TransitionLogic, CoverQueueLogic, LifecycleLogic, DspEngine)
# together with the tests in app/src/test and the test-only
# android.content / org.json stand-ins in unit-tests/fakes, then runs
# them on a plain JVM. The fakes are in no Gradle source set and
# never ship in the APK; on device the real framework classes run.
#
# Prerequisites: JDK 17 and kotlinc (Kotlin 2.0.x, matching the app).
# Locations are searched in this order: $JAVA_HOME / $KOTLINC,
# PATH, ~/android-toolchain (this project's local toolchain),
# Android Studio's bundled Kotlin.
set -eu
cd "$(dirname "$0")"

find_java() {
    if [ -n "${JAVA_HOME:-}" ] && [ -x "$JAVA_HOME/bin/java" ]; then
        echo "$JAVA_HOME/bin/java"; return
    fi
    if command -v java >/dev/null 2>&1; then command -v java; return; fi
    for d in "$HOME"/android-toolchain/jdk-*/bin/java; do
        [ -x "$d" ] && { echo "$d"; return; }
    done
    echo "error: java not found (set JAVA_HOME)" >&2; exit 1
}

find_kotlinc() {
    if [ -n "${KOTLINC:-}" ] && [ -x "$KOTLINC" ]; then echo "$KOTLINC"; return; fi
    if command -v kotlinc >/dev/null 2>&1; then command -v kotlinc; return; fi
    for p in \
        "$HOME/android-toolchain/kotlinc/bin/kotlinc" \
        "/opt/android-studio/plugins/Kotlin/kotlinc/bin/kotlinc" \
        "$HOME/android-studio/plugins/Kotlin/kotlinc/bin/kotlinc" \
        "/Applications/Android Studio.app/Contents/plugins/Kotlin/kotlinc/bin/kotlinc"
    do
        [ -x "$p" ] && { echo "$p"; return; }
    done
    echo "error: kotlinc not found (set KOTLINC)" >&2; exit 1
}

JAVA=$(find_java)
KOTLINC=$(find_kotlinc)
export JAVA_HOME=$(dirname "$(dirname "$JAVA")")
PATH="$JAVA_HOME/bin:$PATH"
export PATH

MAIN=app/src/main/java/io/github/samyarbahrami/samava
TEST=app/src/test/java/io/github/samyarbahrami/samava
OUT=$(mktemp -d "${TMPDIR:-/tmp}/samava-unit-tests.XXXXXX")
trap 'rm -rf "$OUT"' EXIT

echo "Compiling pure sources + tests with $KOTLINC ..."
# shellcheck disable=SC2046
"$KOTLINC" \
    "$MAIN/FxMath.kt" "$MAIN/Models.kt" "$MAIN/LibraryLogic.kt" "$MAIN/TransitionLogic.kt" "$MAIN/CoverQueueLogic.kt" "$MAIN/LifecycleLogic.kt" "$MAIN/DspEngine.kt" "$MAIN/Resampler.kt" "$MAIN/PcmNegotiation.kt" \
    $(find unit-tests/fakes -name '*.kt') \
    $(find "$TEST" -name '*.kt') \
    -include-runtime -d "$OUT/samava-unit-tests.jar"

echo "Running on $("$JAVA" -version 2>&1 | head -1) ..."
"$JAVA" -jar "$OUT/samava-unit-tests.jar"
