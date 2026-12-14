#!/usr/bin/env bash
# Flash size of firmware-shaped probes (ci/size-probe) on the embedded targets,
# as a markdown table: bytes of code, read-only data and initialised data
# (what a flash chip holds), linked with LTO and opt-level z.
#
#   ci/size-report.sh                      # thumbv7em and riscv32imc
#   TARGETS="thumbv7em-none-eabihf" ci/size-report.sh
#   BUDGET_typed_riscv32imc=45000 ci/size-report.sh   # fail above a size
#
# riscv32imc has no prebuilt core, so it is built from source (-Zbuild-std;
# needs the rust-src component). llvm-size comes from the llvm-tools component.
set -euo pipefail

cd "$(dirname "$0")/size-probe"

host=$(rustc -vV | sed -n 's/^host: //p')
size="$(rustc --print sysroot)/lib/rustlib/${host}/bin/llvm-size"
[ -x "$size" ] || size="${size}.exe"
if [ ! -x "$size" ]; then
    echo "llvm-size not found: rustup component add llvm-tools" >&2
    exit 1
fi

targets=${TARGETS:-"thumbv7em-none-eabihf riscv32imc-unknown-none-elf"}
probes=${PROBES:-"typed typed_int value doc ser typed_table newtype decimal decimal_arith decimal_serde complex_serde complex_pair complex_vec complex_arith complex_lenient"}

printf '| target |'
for probe in $probes; do printf ' %s |' "$probe"; done
printf '\n|---|'
for probe in $probes; do printf -- '---:|'; done
printf '\n'

status=0
for target in $targets; do
    extra=()
    env_prefix=()
    if [ "$target" = riscv32imc-unknown-none-elf ]; then
        extra=(-Zbuild-std=core,alloc)
        env_prefix=(env RUSTC_BOOTSTRAP=1)
    fi
    printf '| %s |' "$target"
    for probe in $probes; do
        "${env_prefix[@]}" cargo build --locked --release --quiet "${extra[@]}" \
            --target "$target" --features "$probe"
        # Berkeley format: text (code and read-only data), data, bss.
        flash=$("$size" -B "target/$target/release/probe" | awk 'NR == 2 { print $1 + $2 }')
        printf ' %s |' "$flash"
        budget_name="BUDGET_${probe}_${target%%-*}"
        budget=${!budget_name:-}
        if [ -n "$budget" ] && [ "$flash" -gt "$budget" ]; then
            echo >&2
            echo "$probe on $target: $flash bytes is over the budget of $budget" >&2
            status=1
        fi
    done
    printf '\n'
done
exit $status
