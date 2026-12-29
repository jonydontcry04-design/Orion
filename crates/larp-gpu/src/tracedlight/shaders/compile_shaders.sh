#!/usr/bin/env bash
# Compiles these shaders again and writes SHA256SUMS. Set DXC to a dxc of 1.8 or later.
# The five of larp-more-better are kept as it ships them (dxcompiler 1.10.2611.19), so another
# dxc gives other bytes for them: name only what you changed.
set -euo pipefail
cd "$(dirname "$0")"
compile() {
    local name=$1 source=$2
    shift 2
    "${DXC:-dxc}" -nologo -T cs_6_6 -E main -HV 2021 -O3 -Qstrip_reflect -Qstrip_debug -WX "$@" -I . \
        -Fo "$name.dxil" "$source.hlsl"
}
for name in "$@"; do
    case $name in
        pt_ao_trace) compile "$name" pt_standalone_ao -DHALF_RES_TRACE ;;
        *) compile "$name" "$name" ;;
    esac
done
sha256sum --text ./*.dxil ./*.hlsl ./*.hlsli | sed 's|\./||' > SHA256SUMS
