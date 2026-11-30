#!/usr/bin/env bash
# Dictation accuracy benchmark: renders the TTS clips if needed, then runs
# every model found on disk through the dictation pipeline and writes
# target/accuracy/results/summary.md.
#
#   tests/accuracy/run.sh                      # base and vocab on every model
#   HEED_BENCH_VARIANTS=base,vocab,vocab+batch tests/accuracy/run.sh
#   HEED_BENCH_MODELS=small=/path/whisper-small-Q8_0.gguf tests/accuracy/run.sh
#   HEED_BENCH_QUICK=1 tests/accuracy/run.sh   # one voice per condition
set -euo pipefail

cd "$(dirname "$0")/../.."
export PATH="$HOME/.cargo/bin:$PATH"
tests/accuracy/generate_clips.sh >/dev/null
CMAKE_POLICY_VERSION_MINIMUM=3.5 cargo test --lib accuracy::bench::accuracy_benchmark \
  -- --ignored --nocapture --test-threads=1
