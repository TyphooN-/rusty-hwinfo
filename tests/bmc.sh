#!/usr/bin/env bash
# End-to-end sampler test. Fixed tool paths, no host devices, credentials or network.
set -euo pipefail
umask 077
bin=${1:-${CARGO_TARGET_DIR:-target}/debug}
work=$(mktemp -d "${TMPDIR:-/tmp}/hwinfo-bmc.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
mkdir -p "$work/user" "$work/tools"
# The shell fixtures are the only executables visible at the provider paths.
cat > "$work/tools/ipmitool" <<'SH'
#!/usr/bin/bash
set -eu
printf '%s\n' "$*" >> /work/calls
case "$*" in
  '-I open -c sensor list') ;;
  '-I lanplus -C 17 -L USER -H board.invalid -U observer -f /dev/stdin -c sensor list')
    read -r input; [[ $input == transport-fixture ]] ;;
  *) exit 42 ;;
esac
printf 'CPU1 Temp,32.500,degrees C,ok,na,na,na,na,na,na\nPower,180.125,Watts,ok,na,na,na,na,na,na\n'
SH
cat > "$work/tools/curl" <<'SH'
#!/usr/bin/bash
set -eu
printf '%s\n' "$*" >> /work/calls
read -r input; [[ $input == transport-fixture ]]
[[ $1 == -q && $* == *'--proto =https'* && $* == *'--netrc-file /dev/stdin'* ]]
for arg; do case "$arg" in --insecure|--location|-k|-L|--user|-u) exit 43;; esac; done
case "${!#}" in
  https://board.invalid/redfish/v1/Chassis/1/Thermal) printf '{"Fans":[{"Name":"FAN1","ReadingUnits":"RPM","Reading":0}]}\n200' ;;
  https://board.invalid/redfish/v1/Chassis/1/Power) printf '{"PowerControl":[{"Name":"Chassis","PowerConsumedWatts":160}],"PowerSupplies":[{"Name":"PS 1","MemberId":"A","PowerInputWatts":200,"PowerOutputWatts":175}]}\n200' ;;
  https://board.invalid/redfish/v1/Chassis/1/Sensors) printf '{"Members":[{"@odata.id":"/redfish/v1/Chassis/1/Sensors/2"}]}\n200' ;;
  https://board.invalid/redfish/v1/Chassis/1/Sensors/2) printf '{"Name":"DIMM B1","ReadingType":"Temperature","ReadingUnits":"Cel","Reading":40}\n200' ;;
  https://board.invalid/redfish/v1/Chassis/2/Thermal) printf '{}\n302' ;;
  *) exit 44 ;;
esac
SH
chmod 700 "$work/tools/"*
printf 'transport-fixture\n' > "$work/input"
ln -s input "$work/link"
run=(bwrap --unshare-all --die-with-parent --clearenv --ro-bind /usr/lib /usr/lib --symlink usr/lib /lib64 --symlink usr/lib /lib
     --ro-bind /usr/bin/bash /usr/bin/bash --ro-bind "$work/tools/ipmitool" /usr/bin/ipmitool --ro-bind "$work/tools/curl" /usr/bin/curl
     --proc /proc --dev /dev --dir /sys --bind "$work" /work --bind "$work/user" "/run/user/$UID"
     --ro-bind "$bin/hwinfo-bmc" /sample --ro-bind "$bin/rusty-hwinfo" /reader --chdir /)
"${run[@]}" /reader --json | jq -e 'all(.groups[]; .kind != "bmc")' >/dev/null
[[ ! -e $work/calls ]]
"${run[@]}" /sample local rack1
"${run[@]}" /reader --json | jq -e '[.groups[] | select(.kind=="bmc") | .sensors[].value] == [180.125,32.5]' >/dev/null
"${run[@]}" /sample ipmi rack1 board.invalid observer /work/input
"${run[@]}" /reader --once | grep -F 'BMC · rack1 · IPMI 2.0'
"${run[@]}" /sample redfish rack1 board.invalid 1 /work/input
"${run[@]}" /reader --json | jq -e '[.groups[] | select(.kind=="bmc") | .sensors[].value] == [200,175,160,0,87.5] and
    any(.groups[].sensors[]; .id=="efficiency.A" and .kind=="percent" and .method=="bmc" and .sampleMs > 0)' >/dev/null
"${run[@]}" /sample redfish-sensors rack1 board.invalid 1 /work/input
"${run[@]}" /reader --json | jq -e '[.groups[] | select(.kind=="bmc") | .sensors[].value] == [40]' >/dev/null
cache="$work/user/hwinfo-bmc/sensors.json"
cp "$cache" "$work/good"
if "${run[@]}" /sample redfish rack1 board.invalid 2 /work/input 2>/dev/null; then exit 1; fi
cp "$work/calls" "$work/pre"
reject() {
  if "${run[@]}" /sample "$@" 2>/dev/null; then exit 1; fi
  cmp "$work/pre" "$work/calls"; cmp "$cache" "$work/good"
}
reject local '../bad'
reject ipmi rack1 '-invalid' observer /work/input
reject redfish rack1 'unsafe@other.invalid' 1 /work/input
reject redfish rack1 board.invalid '../other' /work/input
reject redfish rack1 board.invalid 1 /work/link
chmod 644 "$work/input"
reject ipmi rack1 board.invalid observer /work/input
reject redfish rack1 board.invalid 1 /work/input
if grep -q 'transport-fixture' "$work/calls" "$cache"; then exit 1; fi
printf 'BMC: passive default, IPMI, Redfish, private inputs, redirect and no-overwrite checks passed.\n'
