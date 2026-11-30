#!/usr/bin/env bash
# Renders tests/accuracy/corpus.tsv with macOS voices into 16 kHz mono WAVs:
#   <out>/<voice-key>/<sentence-id>.wav
# Noise, level and silence variants are derived from these at benchmark time.
# Usage: generate_clips.sh [out-dir]   (default: target/accuracy/clips)
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
out="${1:-$here/../../target/accuracy/clips}"
corpus="$here/corpus.tsv"

# key|voice|words-per-minute. Default speech is ~175 wpm; 270 is fast speech,
# 230 feeds the mumbled condition.
voices=(
  "us|Samantha|175"
  "gb|Daniel|175"
  "in|Rishi|175"
  "au|Karen|175"
  "ie|Moira|175"
  "za|Tessa|175"
  "hi|Lekha|175"
  "de|Anna|175"
  "us_fast|Samantha|270"
  "gb_fast|Daniel|270"
  "in_230|Rishi|230"
  "ie_230|Moira|230"
)

command -v say >/dev/null && command -v afconvert >/dev/null || {
  echo "generate_clips.sh needs macOS say and afconvert" >&2
  exit 1
}

render() {
  local key="$1" voice="$2" rate="$3" id="$4" text="$5" out="$6"
  local wav="$out/$key/$id.wav"
  [[ -s "$wav" ]] && return 0
  local aiff
  aiff="$(mktemp -t heedclip).aiff"
  say -v "$voice" -r "$rate" -o "$aiff" -- "$text"
  afconvert -f WAVE -d LEI16@16000 -c 1 "$aiff" "$wav"
  rm -f "$aiff"
}
export -f render

jobs=()
for spec in "${voices[@]}"; do
  IFS='|' read -r key voice rate <<<"$spec"
  mkdir -p "$out/$key"
  while IFS=$'\t' read -r id _tags _reference spoken _entities; do
    [[ -z "$id" || "$id" == \#* ]] && continue
    jobs+=("$key" "$voice" "$rate" "$id" "$spoken")
  done <"$corpus"
done

printf '%s\0' "${jobs[@]}" |
  xargs -0 -n 5 -P "$(sysctl -n hw.ncpu)" bash -c 'render "$@" "'"$out"'"' _

echo "Clips in $out: $(find "$out" -name '*.wav' | wc -l | tr -d ' ')"
