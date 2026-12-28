@echo off
rem ============================================================================
rem  Compila AdamPDFreader desde Windows y deja los programas en la carpeta dist.
rem
rem  Con doble clic muestra un menu. Desde una consola tambien se puede usar asi:
rem     compilar.bat windows       compilar.bat windows-arm    compilar.bat linux
rem     compilar.bat android       compilar.bat todo           compilar.bat pruebas
rem     compilar.bat revisar       compilar.bat preparar-android
rem     compilar.bat crear-firma   compilar.bat firma-github
rem
rem  Este archivo no lleva acentos a proposito: la consola de Windows los muestra
rem  mal segun como este configurada.
rem ============================================================================
setlocal EnableExtensions DisableDelayedExpansion
title Compilar AdamPDFreader
cd /d "%~dp0"

set "SYS=%SystemRoot%\System32"
set "PF86=%ProgramFiles(x86)%"
set "INSTALADOR=%PF86%\Microsoft Visual Studio\Installer"
set "RUST_MINIMO=95"
set "BUILD_TOOLS=36.0.0"

rem La version sale de Cargo.toml; el NDK y la API, de android\app\build.gradle.
set "VERSION="
for /f "tokens=2 delims== " %%v in ('findstr /b /c:"version = " Cargo.toml') do if not defined VERSION set "VERSION=%%~v"
if not defined VERSION (
    echo No se encontro la version en Cargo.toml.
    exit /b 1
)
for /f "tokens=3" %%v in ('findstr /c:"ndkVersion = " android\app\build.gradle') do set "NDK=%%v"
set "NDK=%NDK:'=%"
for /f "tokens=3" %%v in ('findstr /c:"compileSdk = " android\app\build.gradle') do set "API=%%v"
rem La firma se guarda fuera del proyecto, para que nunca se suba al repositorio.
rem android\app\build.gradle la busca en este mismo lugar.
set "FIRMA=%USERPROFILE%\AdamPDFreader-firma"
set "NOMBRE=AdamPDFreader-v%VERSION%"

if "%~1"=="" goto menu
set "TAREA="
for %%t in (windows windows-arm linux android todo pruebas revisar preparar-android crear-firma firma-github) do if /i "%~1"=="%%t" set "TAREA=%%t"
if not defined TAREA (
    echo No conozco la opcion "%~1".
    echo Opciones: windows, windows-arm, linux, android, todo, pruebas, revisar,
    echo           preparar-android, crear-firma, firma-github
    exit /b 1
)
call :%TAREA%
exit /b %errorlevel%


:menu
cls
echo.
echo   AdamPDFreader %VERSION%
echo   ------------------------------------------
echo   1. Windows (Intel y AMD)
echo   2. Windows ARM
echo   3. Linux (instalador .deb y .tar.gz)
echo   4. Android (APK)
echo   5. Todos los anteriores
echo.
echo   6. Revisar que falta instalar
echo   7. Preparar Android (descarga lo necesario)
echo   8. Ejecutar las pruebas automaticas
echo   9. Crear la firma de Android (una sola vez)
echo  10. Copiar la firma a GitHub
echo   0. Salir
echo.
echo   Mac y iPhone no se pueden compilar desde Windows: salen por GitHub.
echo.
set "OPCION="
set /p "OPCION=  Elegi una opcion: "
if not defined OPCION exit /b 0
set "OPCION=%OPCION:"=%"
set "TAREA="
if "%OPCION%"=="0" exit /b 0
if "%OPCION%"=="1" set "TAREA=windows"
if "%OPCION%"=="2" set "TAREA=windows-arm"
if "%OPCION%"=="3" set "TAREA=linux"
if "%OPCION%"=="4" set "TAREA=android"
if "%OPCION%"=="5" set "TAREA=todo"
if "%OPCION%"=="6" set "TAREA=revisar"
if "%OPCION%"=="7" set "TAREA=preparar-android"
if "%OPCION%"=="8" set "TAREA=pruebas"
if "%OPCION%"=="9" set "TAREA=crear-firma"
if "%OPCION%"=="10" set "TAREA=firma-github"
if not defined TAREA goto menu
echo.
call :%TAREA%
echo.
pause
goto menu


rem ============================================================================
rem  Compilar
rem ============================================================================

:windows
call :titulo "Windows (Intel y AMD)"
call :hay_rust || exit /b 1
call :hay_msvc x64 || exit /b 1
call :compilar_exe x86_64-pc-windows-msvc windows
exit /b %errorlevel%

:windows-arm
call :titulo "Windows ARM"
call :hay_rust || exit /b 1
call :hay_msvc arm64 || exit /b 1
call :compilar_exe aarch64-pc-windows-msvc windows-arm64
exit /b %errorlevel%

:compilar_exe
rem %1: sistema segun Rust. %2: final del nombre del archivo.
call :destino_rust %1 || exit /b 1
rem Incluye en el .exe la biblioteca de C de Microsoft, para que funcione en cualquier
rem Windows aunque no tenga instalado el "Visual C++ Redistributable".
set "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS=-C target-feature=+crt-static"
set "CARGO_TARGET_AARCH64_PC_WINDOWS_MSVC_RUSTFLAGS=-C target-feature=+crt-static"
rem El ajuste fino de Cargo.toml (LTO) hace que el ultimo paso tarde varios minutos y
rem parezca trabado. Se deja para las versiones que publica GitHub.
set "CARGO_PROFILE_RELEASE_LTO=off"
set "CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16"
echo La primera vez puede tardar bastante. Las siguientes son mucho mas rapidas.
echo.
cargo build --release --locked --bin AdamPDFreader --target %1 || (
    call :error "La compilacion fallo. El motivo esta en los mensajes de arriba."
    exit /b 1
)
call :entregar "target\%1\release\AdamPDFreader.exe" "%NOMBRE%-%2.exe"
exit /b %errorlevel%

:linux
call :titulo "Linux"
if not exist dist mkdir dist
call :hay_linux || exit /b 1
rem Se usa "||" y no "if errorlevel 1" porque un programa que se cierra de golpe
rem devuelve un numero negativo.
set "FALLO="
if "%LINUX%"=="docker" (
    docker run --rm -v "%CD%:/proyecto" -v adampdfreader-cargo:/usr/local/cargo/registry -v adampdfreader-target:/target -e CARGO_TARGET_DIR=/target -w /proyecto rust:1-bookworm sh empaquetado/linux-paquete.sh || set "FALLO=1"
) else (
    wsl.exe -e sh empaquetado/linux-paquete.sh || set "FALLO=1"
)
if defined FALLO (
    call :error "La compilacion fallo. El motivo esta en los mensajes de arriba."
    exit /b 1
)
exit /b 0

:android
call :titulo "Android"
call :hay_rust || exit /b 1
call :hay_msvc x64 || exit /b 1
call :hay_java || exit /b 1
call :hay_sdk || exit /b 1
for %%t in (aarch64-linux-android armv7-linux-androideabi x86_64-linux-android) do call :destino_rust %%t || exit /b 1
cargo ndk --version >nul 2>nul
if errorlevel 1 (
    echo Instalando cargo-ndk. Es una sola vez y tarda unos minutos...
    cargo install cargo-ndk --locked || exit /b 1
)
if not exist "%FIRMA%\firma.properties" (
    echo   [AVISO] Todavia no creaste la firma: el APK va a llevar una de prueba y no se
    echo           va a poder instalar encima de otro. Es la opcion 9 del menu.
    echo.
)
pushd android
call gradlew.bat assembleRelease
set "RESULTADO=%errorlevel%"
popd
if not "%RESULTADO%"=="0" (
    call :error "La compilacion fallo. El motivo esta en los mensajes de arriba."
    exit /b 1
)
call :entregar "android\app\build\outputs\apk\release\app-release.apk" "%NOMBRE%-android.apk"
exit /b %errorlevel%

:todo
rem Si uno falla, se sigue con los demas y al final se muestra como salio cada uno.
set "BIEN="
set "MAL="
for %%s in (windows windows-arm linux android) do call :uno_de_todos %%s
call :titulo "Resumen"
if defined BIEN echo   Compilados:%BIEN%
if defined MAL echo   Sin compilar:%MAL%
if defined MAL exit /b 1
exit /b 0

:uno_de_todos
call :%1
if errorlevel 1 (set "MAL=%MAL% %1") else set "BIEN=%BIEN% %1"
exit /b 0

:pruebas
call :titulo "Pruebas automaticas"
call :hay_rust || exit /b 1
call :hay_msvc x64 || exit /b 1
cargo test --locked || (
    call :error "Alguna prueba fallo. El detalle esta arriba."
    exit /b 1
)
echo.
echo   Todas las pruebas pasaron.
exit /b 0


rem ============================================================================
rem  Revisar e instalar lo que hace falta
rem ============================================================================

:revisar
call :titulo "Que hay instalado"
call :estado hay_rust "Rust"
call :estado "hay_msvc x64" "Windows: herramientas de C++"
call :estado "hay_msvc arm64" "Windows ARM: herramientas de C++ para ARM64"
call :estado hay_linux "Linux: WSL o Docker"
call :estado hay_java "Android: Java"
call :estado hay_sdk "Android: SDK y NDK"
call :estado hay_firma "Android: firma propia"
exit /b 0

:estado
rem %1: revision a ejecutar. %2: nombre para mostrar.
call :%~1 >"%TEMP%\adampdf-revisar.txt" 2>&1
if errorlevel 1 (
    echo   [FALTA] %~2
    type "%TEMP%\adampdf-revisar.txt"
) else (
    echo   [ OK  ] %~2
)
del "%TEMP%\adampdf-revisar.txt" >nul 2>nul
exit /b 0

:hay_rust
set "RUST="
for /f "tokens=2" %%v in ('rustc --version 2^>nul') do set "RUST=%%v"
if not defined RUST (
    call :error "Falta Rust. Se instala desde https://rustup.rs"
    exit /b 1
)
for /f "tokens=2 delims=." %%v in ("%RUST%") do set "RUST_MENOR=%%v"
if %RUST_MENOR% LSS %RUST_MINIMO% (
    call :error "Rust %RUST% es viejo: hace falta 1.%RUST_MINIMO% o posterior. Ejecuta: rustup update"
    exit /b 1
)
exit /b 0

:hay_msvc
rem %1: x64 o arm64. Incluye las versiones Insiders de Visual Studio.
set "MSVC="
if exist "%INSTALADOR%\vswhere.exe" (
    pushd "%INSTALADOR%"
    for /f "delims=" %%f in ('.\vswhere.exe -prerelease -products * -find VC\Tools\MSVC\**\lib\%1\libcmt.lib') do set "MSVC=%%f"
    popd
)
if defined MSVC exit /b 0
if "%1"=="arm64" (
    call :error "Falta el componente de ARM64 de Visual Studio."
    echo           Abri "Visual Studio Installer", toca Modificar y, en Componentes
    echo           individuales, busca ARM64. Marca "Herramientas de compilacion de
    echo           MSVC para ARM64/ARM64EC", la mas reciente.
) else (
    call :error "Faltan las herramientas de C++ de Visual Studio."
    echo           Abri "Visual Studio Installer", toca Modificar y marca
    echo           "Desarrollo para el escritorio con C++".
)
exit /b 1

:destino_rust
rustup target list --installed | findstr /x /c:"%1" >nul
if not errorlevel 1 exit /b 0
echo Agregando a Rust el sistema %1...
rustup target add %1 || (
    call :error "No se pudo descargar. Revisa la conexion a Internet."
    exit /b 1
)
exit /b 0

:hay_linux
rem Docker, si esta abierto, da un programa compatible con mas distribuciones.
set "LINUX="
docker info >nul 2>nul && set "LINUX=docker"
if defined LINUX exit /b 0
wsl.exe -e true >nul 2>nul
if errorlevel 1 (
    call :error "Falta un Linux donde compilar."
    echo           Abri PowerShell como administrador y ejecuta: wsl --install
    echo           Despues reinicia la PC. Si usas Docker, alcanza con abrirlo.
    exit /b 1
)
wsl.exe -e sh empaquetado/linux-paquete.sh --revisar || exit /b 1
set "LINUX=wsl"
exit /b 0

:hay_java
rem Sirve cualquier Java desde el 17. Se prueba cada lugar habitual, porque puede
rem haber varios instalados y que el predeterminado sea uno viejo.
set "JAVA_OK="
if defined JAVA_HOME call :probar_java "%JAVA_HOME%"
for /d %%d in ("%ProgramFiles%\Eclipse Adoptium\jdk-*") do call :probar_java "%%d"
for /d %%d in ("%ProgramFiles%\Java\jdk*") do call :probar_java "%%d"
for /d %%d in ("%ProgramFiles%\Microsoft\jdk-*") do call :probar_java "%%d"
call :probar_java "%ProgramFiles%\Android\Android Studio\jbr"
if not defined JAVA_OK (
    call :error "Falta Java 17 o posterior."
    echo           Se instala desde https://adoptium.net
    exit /b 1
)
set "JAVA_HOME=%JAVA_OK%"
exit /b 0

:probar_java
if defined JAVA_OK exit /b 0
if not exist "%~1\bin\javac.exe" exit /b 0
if not exist "%~1\release" exit /b 0
set "JAVA_MAYOR="
for /f "tokens=2 delims==" %%v in ('findstr /b /c:"JAVA_VERSION=" "%~1\release"') do for /f "delims=.+-" %%m in ("%%~v") do set "JAVA_MAYOR=%%m"
if not defined JAVA_MAYOR exit /b 0
if %JAVA_MAYOR% GEQ 17 set "JAVA_OK=%~1"
exit /b 0

:hay_firma
if exist "%FIRMA%\firma.jks" if exist "%FIRMA%\firma.properties" exit /b 0
call :error "Todavia no hay una firma propia para Android."
echo           Usa la opcion 9 del menu, o: compilar.bat crear-firma
exit /b 1

:buscar_sdk
set "SDK="
if defined ANDROID_HOME if exist "%ANDROID_HOME%\" set "SDK=%ANDROID_HOME%"
if not defined SDK if defined ANDROID_SDK_ROOT if exist "%ANDROID_SDK_ROOT%\" set "SDK=%ANDROID_SDK_ROOT%"
if not defined SDK set "SDK=%LOCALAPPDATA%\Android\Sdk"
exit /b 0

:sdk_completo
if not exist "%SDK%\platforms\android-%API%\android.jar" exit /b 1
if not exist "%SDK%\build-tools\%BUILD_TOOLS%\" exit /b 1
if not exist "%SDK%\ndk\%NDK%\source.properties" exit /b 1
exit /b 0

:hay_sdk
call :buscar_sdk
call :sdk_completo
if errorlevel 1 (
    call :error "Falta el SDK de Android o alguna de sus partes."
    echo           Usa la opcion 7 del menu, o: compilar.bat preparar-android
    exit /b 1
)
set "ANDROID_HOME=%SDK%"
set "ANDROID_SDK_ROOT="
exit /b 0

:preparar-android
call :titulo "Preparar Android"
call :hay_java || exit /b 1
call :buscar_sdk
call :sdk_completo
if not errorlevel 1 (
    echo Ya esta todo instalado en:
    echo   %SDK%
    exit /b 0
)
echo Se va a descargar de Google el SDK de Android, sin Android Studio.
echo Ocupa varios GB y queda en:
echo   %SDK%
echo.
echo Durante la instalacion te va a mostrar las licencias de Google. Para
echo aceptarlas hay que escribir y, y despues Enter.
echo.
set "SEGUIR="
set /p "SEGUIR=Continuar? (S/N): "
if /i not "%SEGUIR%"=="S" (
    echo No se descargo nada.
    exit /b 1
)
set "GESTOR=%SDK%\cmdline-tools\latest\bin\sdkmanager.bat"
if exist "%GESTOR%" goto instalar_paquetes
if exist "%SDK%\cmdline-tools\latest\" (
    call :error "La carpeta cmdline-tools\latest existe pero esta incompleta. Borrala y volve a intentar."
    exit /b 1
)
set "BAJADA=%TEMP%\adampdf-android"
if exist "%BAJADA%" rmdir /s /q "%BAJADA%"
mkdir "%BAJADA%"
echo Descargando las herramientas...
"%SYS%\curl.exe" -fL --retry 3 -o "%BAJADA%\herramientas.zip" https://dl.google.com/android/repository/commandlinetools-win_latest.zip
if errorlevel 1 (
    call :error "No se pudo descargar. Bajalas a mano: seccion Command line tools only de"
    echo           https://developer.android.com/studio
    echo           y descomprimilas en %SDK%\cmdline-tools\latest
    exit /b 1
)
"%SYS%\tar.exe" -xf "%BAJADA%\herramientas.zip" -C "%BAJADA%"
if errorlevel 1 (
    call :error "El archivo descargado no se pudo descomprimir."
    exit /b 1
)
if not exist "%SDK%\cmdline-tools" mkdir "%SDK%\cmdline-tools"
"%SYS%\xcopy.exe" "%BAJADA%\cmdline-tools" "%SDK%\cmdline-tools\latest" /e /i /q /y >nul
rmdir /s /q "%BAJADA%"
if not exist "%GESTOR%" (
    call :error "No se pudieron copiar las herramientas a %SDK%"
    exit /b 1
)

:instalar_paquetes
call "%GESTOR%" --sdk_root="%SDK%" "platform-tools" "platforms;android-%API%" "build-tools;%BUILD_TOOLS%" "ndk;%NDK%"
call :sdk_completo
if errorlevel 1 (
    call :error "La instalacion no se completo. Podes volver a elegir esta opcion para seguir."
    exit /b 1
)
echo.
echo   Listo. Ya podes compilar para Android.
exit /b 0


rem ============================================================================
rem  Firma de Android
rem ============================================================================

:crear-firma
call :titulo "Crear la firma de Android"
rem Nunca se pisa una firma existente: perderla obliga a desinstalar la aplicacion.
if exist "%FIRMA%\firma.jks" (
    echo Ya tenes una firma en:
    echo   %FIRMA%
    echo No se cambio nada.
    exit /b 0
)
call :hay_java || exit /b 1
if not exist "%FIRMA%\" mkdir "%FIRMA%"
set "CLAVE="
for /f %%c in ('powershell -NoProfile -Command "$b=New-Object byte[] 24; [Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($b); [BitConverter]::ToString($b).Replace('-','')"') do set "CLAVE=%%c"
if not defined CLAVE (
    call :error "No se pudo generar la contrasena de la firma."
    exit /b 1
)
"%JAVA_HOME%\bin\keytool.exe" -genkeypair -keystore "%FIRMA%\firma.jks" -storetype PKCS12 -alias adampdfreader -keyalg RSA -keysize 4096 -validity 10950 -dname "CN=AdamPDFreader" -storepass:env CLAVE || (
    set "CLAVE="
    call :error "No se pudo crear la firma."
    exit /b 1
)
>"%FIRMA%\firma.properties" echo clave=%CLAVE%
set "CLAVE="
echo.
echo   Listo. La firma quedo en:
echo     %FIRMA%
echo.
echo   IMPORTANTE: guarda una copia de esa carpeta en un lugar seguro, como un
echo   pendrive. Si la perdes, las versiones nuevas no se van a poder instalar
echo   encima de las anteriores. No la compartas ni la pongas en el proyecto.
exit /b 0

:firma-github
call :titulo "Copiar la firma a GitHub"
call :hay_firma || exit /b 1
echo GitHub necesita la firma para que sus APK sean compatibles con los tuyos.
echo Queda guardada como secreto: nadie la puede ver, ni siquiera vos.
echo.
echo   1. En tu repositorio, entra en Settings, Secrets and variables, Actions.
echo   2. Toca "New repository secret".
echo   3. En Name escribi:  FIRMA_ANDROID
powershell -NoProfile -Command "Set-Clipboard -Value ([Convert]::ToBase64String([IO.File]::ReadAllBytes($env:FIRMA + '\firma.jks')))" || (
    call :error "No se pudo copiar al portapapeles."
    exit /b 1
)
echo   4. En Secret pega con Ctrl+V: la firma ya esta en el portapapeles.
echo   5. Toca "Add secret".
echo.
echo Cuando termines, volve aca.
pause
echo.
powershell -NoProfile -Command "Set-Clipboard -Value ((Get-Content ($env:FIRMA + '\firma.properties')) -replace '^clave=','')" || (
    call :error "No se pudo copiar al portapapeles."
    exit /b 1
)
echo   6. Toca otra vez "New repository secret".
echo   7. En Name escribi:  FIRMA_ANDROID_CLAVE
echo   8. En Secret pega con Ctrl+V: ahora esta copiada la contrasena.
echo   9. Toca "Add secret".
echo.
echo Cuando termines, volve aca para borrarla del portapapeles.
pause
powershell -NoProfile -Command "Set-Clipboard -Value ' '"
echo.
echo   Listo. Desde el proximo push, GitHub firma el APK con tu firma.
exit /b 0


rem ============================================================================
rem  Ayudas
rem ============================================================================

:titulo
echo.
echo ===== %~1 =====
exit /b 0

:error
echo   [ERROR] %~1
exit /b 0

:entregar
rem %1: archivo compilado. %2: nombre final en dist.
if not exist dist mkdir dist
copy /y "%~1" "dist\%~2" >nul
if errorlevel 1 (
    call :error "Compilo bien, pero no se pudo copiar a dist\%~2. Si lo tenes abierto, cerralo."
    exit /b 1
)
echo.
echo   Listo: dist\%~2
exit /b 0
