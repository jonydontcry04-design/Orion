#!/usr/bin/env bash
# Compiles the path tracer's shaders and writes SHA256SUMS. Set DXC to a dxc of 1.8 or later.
#   compile_shaders.sh            all of them
#   compile_shaders.sh aim shoot  only those
set -euo pipefail
cd "$(dirname "$0")"
# source, entry, output, options
jobs='
path cellsFind cellsFind
path paths paths
stages tally tally
stages tallyMore tallyMore
stages tallyNone tallyNone
stages cellsAim cellsAim
stages cellsSettle cellsSettle
stages hints hints
stages aim aim
stages shoot shoot
stages shade shade -DLIGHT_ONES
stages shadeHeavy shadeHeavy -DHEAVY
stages leafSun leafSun
stages goOn goOn -DGOING
stages settle settle
stages choose choose
stages look look
stages mix mix
stages evenFind evenFind
stages even even
path skin skin
path fog fog
trace settings settings
trace ready ready
trace grid grid
trace notes notes
trace sunTrace sunTrace
trace sunCompose sunCompose
gather begin begin
gather gbufferFull gbufferFullA
gather gbufferFull gbufferFullB -DGATHER_B
gather paint paintA -DPAINT
gather paint paintB -DPAINT -DGATHER_B
scene records records
sun sunRecords sunRecords
sun sunInputs sunInputs
night nightInputs nightInputs
materials materials materials
materials series series
lamps lampsBegin lampsBegin
lamps lampsMask lampsMask
lamps lampsCopy lampsCopy
lamps sky sky
lamps skyFine skyFine
lamps clouds clouds
instead putLight putLight -DLIGHT
instead putWaves putWaves -DWAVES
instead putGleam putGleam -DGLEAM -DTABLES
instead putGleam putGleamB -DGLEAM -DBLUR
instead wideCone wideCone -DCONE
instead noProbes noProbes -DPROBES
instead noTiles noTiles -DTILES
instead lampsSame lampsSame -DSAME
instead lampsNone lampsNone -DLAMPS -DTABLES
instead lampsKnown lampsKnown -DLAMPS -DTABLES
instead lampsTaken lampsTaken -DLAMPS -DTABLES
instead fogLight fogLight -DFOG
matter matter matter
matter matter matterLists -DLISTS
pane glassInputs glassInputs
pane noPanes noPanes -DTILES
pane glassPut glassPut -DPUT
glass glassFind glassFind
glass glassTally glassTally
glass glassTrace glassTrace
glass glassMix glassMix
pane waterBegin waterBegin -DWATER
pane waterInputs waterInputs -DWATER
pane waterPut waterPut -DPUT -DWATER
glass waterFind waterFind -DWATER
glass waterTally waterTally -DWATER
glass waterTrace waterTrace -DWATER
glass waterMix waterMix -DWATER
motion moved moved
clean cleanKeep cleanKeep
clean cleanSpread cleanSpread
clean sunTurn sunTurn
clean sunKeep sunKeep
'
wanted=" $* "
while read -r source entry output options; do
    [ -n "$source" ] || continue
    [ $# -eq 0 ] || [[ $wanted == *" $output "* ]] || continue
    while [ "$(jobs -rp | wc -l)" -ge "${JOBS:-4}" ]; do wait -n; done
    # shellcheck disable=SC2086
    "${DXC:-dxc}" -nologo -T cs_6_6 -E "$entry" -O3 -Ges -WX -HV 2021 -Qstrip_reflect -Qstrip_debug \
        $options -Fo "$output.dxil" "$source.hlsl" &
done <<< "$jobs"
while [ "$(jobs -rp | wc -l)" -gt 0 ]; do wait -n; done
sha256sum --text ./*.dxil ./*.hlsl ./*.hlsli | sed 's|\./||' > SHA256SUMS
