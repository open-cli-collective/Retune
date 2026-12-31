# The menus, dialogs and window titles. PLATFORM() is "macos", "windows" or "linux".
# "&" stands before the letter that opens an item on Windows and Linux.

## Menu: the app itself

menu-preferences = Preferencias…
menu-hide = Ocultar Retune
menu-hide-others = Ocultar otros
menu-show-all = Mostrar todo
menu-quit =
    { PLATFORM() ->
        [macos] Salir de Retune
       *[other] &Salir
    }

## Menu: File

menu-file = Archivo
menu-setup-library = Configurar la biblioteca…
menu-get-info = Obtener información
# The window names this item too: messages.ts.
menu-sync = Sincronizar desde Spotify
menu-lastfm-importer = Importar de Last.fm…
menu-add-files = Añadir archivos locales…
menu-add-folder = Añadir carpeta local…
menu-export = Exportar biblioteca…
menu-restore = Restaurar biblioteca…
menu-merge = Fusionar biblioteca…

## Menu: Edit

menu-edit = Edición
menu-undo = Deshacer
menu-redo = Rehacer
menu-cut = Cor&tar
menu-copy = &Copiar
menu-paste = &Pegar
menu-select-all =
    { PLATFORM() ->
        [macos] Seleccionar todo
       *[other] Seleccionar &todo
    }

## Menu: View

menu-view =
    { PLATFORM() ->
        [macos] Visualización
       *[other] Ver
    }
menu-zoom-in = Ampliar
menu-zoom-out = Reducir
menu-actual-size = Tamaño real
menu-theme = Tema
menu-theme-system = Sistema
menu-theme-light = Claro
menu-theme-dark = Oscuro
menu-browser = Mostrar/ocultar explorador de columnas
menu-zebra = Filas alternas
menu-player = Reproductor

## Menu: Controls

menu-controls = Controles
menu-play-pause = Reproducir/Pausa
# The key that does the same.
key-space = Espacio
menu-previous = Canción anterior
menu-next = Siguiente canción

## Menu: Account

menu-account = Cuenta
menu-connect = Conectar con Spotify…
menu-disconnect = Desconectar
account-connected = Conectado
account-permissions = Conectado, faltan permisos nuevos
account-disconnected = No conectado

## Menu: Window

menu-window = Ventana
menu-minimize =
    { PLATFORM() ->
        [macos] Minimizar
       *[other] &Minimizar
    }
menu-maximize =
    { PLATFORM() ->
        [macos] Zoom
       *[other] Ma&ximizar
    }
menu-close-window =
    { PLATFORM() ->
        [macos] Cerrar ventana
        [windows] Cerrar
       *[other] Ce&rrar ventana
    }

## Menu: Help

menu-help = Ayuda
menu-about = Acerca de Retune
about-text =
    Retune { $version }

    Tus cambios se quedan en este equipo

## Dialogs that choose files

files-audio = Archivos de audio
files-library = Biblioteca de Retune
file-name-library = Biblioteca de Retune

## Before a backup replaces the library

replace-question = ¿Sustituir tu biblioteca? No se puede deshacer.
replace-yes = Sustituir
replace-no = Cancelar

## Window titles

title-preferences = Preferencias
title-importer = Importación de Last.fm

## The importer window, when another player opened it

player-busy = El reproductor no responde.
player-gone = El reproductor se ha cerrado.
player-permission = Primero permite la reproducción de Spotify en la ventana del reproductor.

backup-retune = Guardar copia de Retune…
restore-retune = Restaurar Retune…
backup-saved = Copia verificada y guardada sin audio ni credenciales.
restore-detail = { $date } · { $count } pistas{ $account }. ¿Reemplazar todos los datos de Retune, incluidas las importaciones? Retune se cerrará. Vuelve a abrirlo para terminar. Se guardará una copia en la carpeta de datos.
backup-label = Copia de Retune

relink-folder = Volver a vincular carpeta de música…
relink-detail = Coincidencias { $matched }. Faltan { $missing }. Conflictos { $conflicts }. Solo se actualizarán los vínculos encontrados. No se moverán ni copiarán archivos.
relink-done = Pistas vinculadas { $count }.
relink-action = Vincular

relink-question = Faltan algunos archivos de música. ¿Localizar una carpeta ahora?
