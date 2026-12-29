@echo off
rem Stand-in for STM32_Programmer_CLI.exe, so the UI can be tested without
rem hardware. Point dropflash at it with:
rem   set STM32_PRG_PATH=%CD%\tools\fake-cli\STM32_Programmer_CLI.cmd
rem Set TWO=1 to report a second probe. Set BAD=1 to add an ST-LINK the CLI
rem cannot open (as 2.23.0 reports one). Set FAIL=1 to make every command fail.
rem It prints no progress bars (batch can't easily emit bare CRs); the .sh version does.

echo       STM32CubeProgrammer v2.17.0
echo %* | findstr /c:"-l st-link" >nul && goto list

echo ST-LINK SN  : 066DFF555654725187131726
echo Voltage     : 3.27V
echo Device ID   : 0x469
echo Device name : STM32G47x/G48x
echo Flash size  : 512 KBytes
echo Device type : MCU
echo Device CPU  : Cortex-M4
if defined FAIL (
  echo Error: No STM32 target found!
  exit /b 1
)
echo %* | findstr /c:"displ" >nul && (
  echo OPTION BYTES BANK: 0
  echo.
  echo    Read Out Protection:
  echo.
  echo      RDP          : 0xAA ^(Level 0, no protection^)
  echo.
  echo    User Configuration:
  echo.
  echo      nRST_STOP    : 0x1 ^(No reset generated when entering Stop mode^)
)
echo %* | findstr /c:"-r32" >nul && (
  echo Reading 32-bit memory content
  echo 0x1FFF7590 : 00200041 3233510A 35383931
)
echo %* | findstr /c:" -d " >nul && (
  echo Memory Programming ...
  echo File download complete
  echo Download verified successfully
)
exit /b 0

:list
if defined BAD echo ST-LINK error (DEV_CONNECT_ERR)
echo -------- Connected ST-LINK Probes List --------
if defined BAD (
  echo ST-Link Probe 9 :
  echo    ST-LINK SN  : 9^&1636EAC^&0^&2
  echo    ST-LINK FW  : 
  echo    Board Name  : 
)
echo ST-Link Probe 0 :
echo    ST-LINK SN  : 066DFF555654725187131726
echo    ST-LINK FW  : V2J45M31
echo    Board Name  : NUCLEO-G474RE
if defined TWO (
  echo ST-Link Probe 1 :
  echo    ST-LINK SN  : 003A00283132511738363431
  echo    ST-LINK FW  : V3J15M7
  echo    Board Name  : --
)
exit /b 0
