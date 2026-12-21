; Instalador de Streamingo (Inno Setup 6). No se compila a mano: scripts\instalador.ps1 X.Y.Z
; lo hace con la versión y deja dist\Streamingo-X.Y.Z-instalador.exe.
;
; Se instala solo para el usuario (sin pedir administrador) en %LOCALAPPDATA%\Programs\Streamingo:
; así la actualización automática puede cambiar el exe sin permisos. La configuración
; (%APPDATA%\Streamingo) no se toca al instalar ni al desinstalar.

#ifndef Version
  #error "Falta la versión: ISCC /DVersion=X.Y.Z (o usa scripts\instalador.ps1)"
#endif
; Windows solo admite números en la versión del archivo: «1.7.0-prueba» → «1.7.0».
#define NumVersion Copy(Version, 1, Pos("-", Version + "-") - 1)
#ifndef Avisos
  #define Avisos "..\dist\AVISOS-TERCEROS.txt"
#endif

[Setup]
; El AppId identifica a Streamingo para Windows (actualizar encima, desinstalar): no cambiarlo nunca.
AppId={{518B7681-2A20-473B-A6E4-F9CE89E7DCA1}
AppName=Streamingo
AppVersion={#Version}
AppVerName=Streamingo {#Version}
AppPublisher=sbitasdev
AppPublisherURL=https://github.com/sbitasdev/streamingo
AppSupportURL=https://github.com/sbitasdev/streamingo/issues
AppUpdatesURL=https://github.com/sbitasdev/streamingo/releases
AppCopyright=Copyright (C) 2026 sbitasdev y colaboradores de Streamingo
VersionInfoVersion={#NumVersion}
PrivilegesRequired=lowest
DefaultDirName={autopf}\Streamingo
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
WizardStyle=modern
; Sin preguntar el idioma: el de Windows (español o, si no, inglés).
ShowLanguageDialog=auto
SetupIconFile=..\res\streamingo.ico
UninstallDisplayIcon={app}\streamingo.exe
UninstallDisplayName=Streamingo
OutputDir=..\dist
OutputBaseFilename=Streamingo-{#Version}-instalador
Compression=lzma2/max
SolidCompression=yes
; Si Streamingo está abierto, el instalador pide cerrarlo (es el mutex de una sola instancia).
AppMutex=Streamingo.Instancia
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "escritorio"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "..\target\release\streamingo.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\TERMINOS.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\PRIVACIDAD.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Avisos}"; DestDir: "{app}"; DestName: "AVISOS-TERCEROS.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Streamingo"; Filename: "{app}\streamingo.exe"
Name: "{autodesktop}\Streamingo"; Filename: "{app}\streamingo.exe"; Tasks: escritorio

[Run]
Filename: "{app}\streamingo.exe"; Description: "{cm:LaunchProgram,Streamingo}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Restos de la actualización automática (el exe viejo se aparta como .old.exe).
Type: files; Name: "{app}\streamingo.old.exe"
Type: files; Name: "{app}\streamingo.new.exe"
