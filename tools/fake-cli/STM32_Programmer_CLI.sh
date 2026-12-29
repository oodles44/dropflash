#!/bin/sh
echo "      STM32CubeProgrammer v2.17.0"
case "$*" in
  *"-l st-link"*)
[ -n "$BAD" ] && printf 'ST-LINK error (DEV_CONNECT_ERR)\n'
cat <<'X'
-------- Connected ST-LINK Probes List --------
ST-Link Probe 0 :
   ST-LINK SN  : 066DFF555654725187131726
   ST-LINK FW  : V2J45M31
   Board Name  : NUCLEO-G474RE
X
[ -n "$BAD" ] && printf 'ST-Link Probe 9 :\n   ST-LINK SN  : 9&1636EAC&0&2\n   ST-LINK FW  : \n   Board Name  : \n'
[ -n "$TWO" ] && printf 'ST-Link Probe 1 :\n   ST-LINK SN  : 003A00283132511738363431\n   ST-LINK FW  : V3J15M7\n   Board Name  : --\n'
exit 0;;
esac
# Answer as the probe named by sn= (the first probe if none). The second
# probe is wired to a different chip, so Identify labels them apart.
sn=066DFF555654725187131726
for a in "$@"; do case "$a" in sn=*) sn=${a#sn=};; esac; done
echo "ST-LINK SN  : $sn"
# While the file named by NOTARGET_FILE exists, the target is unplugged.
if [ -n "$NOTARGET_FILE" ] && [ -e "$NOTARGET_FILE" ]; then
  printf 'Voltage     : 0.00V\nError: No STM32 target found!\n'
  exit 1
fi
if [ "$sn" = 003A00283132511738363431 ]; then
  printf 'Voltage     : 3.30V\nDevice ID   : 0x460\nDevice name : STM32G07x/G08x\nFlash size  : 128 KBytes\nDevice type : MCU\nDevice CPU  : Cortex-M0+\n'
else
  printf 'Voltage     : 3.27V\nDevice ID   : 0x469\nDevice name : STM32G47x/G48x\nFlash size  : 512 KBytes\nDevice type : MCU\nDevice CPU  : Cortex-M4\n'
fi
case "$*" in *displ*) printf 'OPTION BYTES BANK: 0\n\n   Read Out Protection:\n\n     RDP          : 0xAA (Level 0, no protection)\n\n   User Configuration:\n\n     nRST_STOP    : 0x1 (No reset generated when entering Stop mode)\n';; esac
case "$*" in *-r32*) printf 'Reading 32-bit memory content\n0x1FFF7590 : 00200041 3233510A 35383931\n';; esac
case "$*" in *" -d "*) printf 'Memory Programming ...\n'; for p in 10 40 70 100; do printf '\r  ######  %s%%' $p; sleep 0.3; done; printf '\nFile download complete\nDownload verified successfully\n';; esac
exit 0
