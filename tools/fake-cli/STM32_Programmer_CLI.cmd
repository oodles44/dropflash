@echo off
rem Stand-in for STM32_Programmer_CLI.exe, so the UI can be tested without
rem hardware. Point dropflash at it with:
rem   set STM32_PRG_PATH=%CD%\tools\fake-cli\STM32_Programmer_CLI.cmd
rem Set TWO=1 to report a second probe. Set BAD=1 to add an ST-LINK the CLI
rem cannot open (as 2.23.0 reports one). Set FAIL=1 to make every command fail.
rem Set NOTARGET_FILE to a path: while that file exists, connects see 0 V.
rem It prints no progress bars (batch can't easily emit bare CRs); the .sh version does.

echo       STM32CubeProgrammer v2.17.0
echo %* | findstr /c:"-l st-link" >nul && goto list

rem Answer as the probe named by sn= (the first probe if none). The second
rem probe is wired to a different chip, so Identify labels them apart.
set "SN=066DFF555654725187131726"
call :take_sn %*
echo ST-LINK SN  : %SN%
rem While the file named by NOTARGET_FILE exists, the target is unplugged.
if defined NOTARGET_FILE if exist "%NOTARGET_FILE%" (
  echo Voltage     : 0.00V
  echo Error: No STM32 target found! If your product embeds Debug Authentication, please perform a discovery using Debug Authentication
  exit /b 1
)
if "%SN%"=="003A00283132511738363431" (
  echo Voltage     : 3.30V
  echo Device ID   : 0x460
  echo Device name : STM32G07x/G08x
  echo Flash size  : 128 KBytes
  echo Device type : MCU
  echo Device CPU  : Cortex-M0+
) else (
  echo Voltage     : 3.27V
  echo Device ID   : 0x469
  echo Device name : STM32G47x/G48x
  echo Flash size  : 512 KBytes
  echo Device type : MCU
  echo Device CPU  : Cortex-M4
)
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

:take_sn
rem Unquoted, batch splits sn=003A... on "=" into "sn" "003A...". dropflash
rem (Rust's Command) quotes it, so it can also arrive whole as "sn=003A...".
if "%~1"=="" exit /b 0
if /i "%~1"=="sn" (
  set "SN=%~2"
  exit /b 0
)
set "A=%~1"
if /i "%A:~0,3%"=="sn=" (
  set "SN=%A:~3%"
  exit /b 0
)
shift
goto take_sn
