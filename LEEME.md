# Orion

Orion es una bifurcación personal de [VODKA](https://git.gtahub.st/skuza/vodka), de **skuza**, que a su vez es una bifurcación independiente para Windows x64 de `larp`, una capa de compatibilidad de Xbox Series. Ejecuta el juego a partir de una copia que tú aportas. Orion conserva el código, los créditos y la licencia del proyecto original (GPL-3.0-or-later). No es una versión oficial de VODKA ni cuenta con el respaldo de sus autores.

**Este repositorio y sus paquetes no contienen archivos, código ni recursos originales del juego, ni partidas, cachés o binarios de SDK privados.** Aporta tu propia copia del juego de Xbox Series. El proyecto es independiente de la desarrolladora y la editora del juego.

> Esta es la guía principal, en español. [README.md](README.md) (en inglés) conserva el texto completo del proyecto original, con sus mediciones, todas las variables de diagnóstico, la compilación y la lista íntegra de créditos.

## Qué es Orion y qué no es

- **Qué cambia respecto al original:** el nombre, los colores y el logotipo; los programas son `orion.exe` y `orion-launcher.exe`; el launcher solo lee las versiones publicadas en el GitHub de este proyecto; y se añaden las correcciones que constan en el historial de Git.
- **De dónde viene:** Orion no tiene página web ni chat. Las versiones se publican solo en su repositorio de GitHub. Cada una consta de `ORION-Setup.exe` y `orion-win64.zip`, con `SHA256SUMS.txt` y `orion-release.json`. Comprueba el hash antes de ejecutar nada y desconfía de cualquier copia obtenida en otro sitio.
- **Sin firma:** los programas y el instalador no llevan firma digital. SmartScreen avisará de un editor desconocido. El hash de `SHA256SUMS.txt` es la única comprobación de origen.
- **Las actualizaciones preguntan primero:** el launcher busca una versión nueva al iniciar y cuando presionas **Buscar actualizaciones**. Solo descarga e instala si aceptas, y solo un paquete cuyo SHA-256 coincida. Una descarga interrumpida continúa donde se quedó. Puedes desactivar la búsqueda en **Ajustes → Launcher → Buscar actualizaciones al iniciar**. La suma viene de la misma versión: detecta una descarga dañada, no un repositorio comprometido.
- **Probado en una sola PC:** una AMD Radeon RX 7600 (8 GB) con un Ryzen 7 5700X y Windows 11. Orion no se ha probado en tarjetas NVIDIA o Intel, en Windows 10 ni en Linux. Lo que se dice aquí sobre ellos procede del proyecto original.
- **Estado:** candidata a versión, no una versión estable. `docs/orion/`, en el código fuente, reúne los informes de prueba y lo que sigue pendiente.

## Proyecto original (VODKA): no son canales de Orion

Estos enlaces pertenecen al proyecto original y se conservan como crédito y referencia. **No distribuyen Orion ni dan soporte para él**: no preguntes allí por estas versiones.

- Página oficial de VODKA: [vodka.build](https://vodka.build/)
- Chat, ayuda y noticias: [VODKA en Fluxer](https://fluxer.gg/KWtkSeP9)
- Apoyar su desarrollo: [Ko-fi](https://ko-fi.com/skuza)
- Código y versiones: [GitHub](https://github.com/skuza-oss/vodka/releases) y [git.gtahub.st/skuza/vodka](https://git.gtahub.st/skuza/vodka)

El proyecto original advierte que hay sitios falsos que se hacen pasar por VODKA y han distribuido malware. Descárgalo solo de los enlaces anteriores y verifica siempre `SHA256SUMS.txt`.

## Requisitos

- **GPU:** **NVIDIA RTX** o **AMD Radeon RX 6000 o posterior (RDNA 2+)**, con **8 GB de VRAM o más**. Sin mesh shaders pueden faltar objetos.
- **AMD Radeon es experimental.** Incluso las tarjetas de gama alta pueden cerrarse, mostrar texturas incompletas o no iniciar. Empieza con FSR y con la generación de fotogramas desactivada.
- Algunas Radeon RX 7000 activan de forma predeterminada el sombreador de los vidrios de los autos. Las RX 6000, RX 9000 y las Radeon no reconocidas lo omiten porque algunos controladores se bloquean al compilarlo; en ese caso, las ventanillas pueden verse oscuras o parpadear.
- Windows 10 u 11 de 64 bits y una CPU x86-64-v3 con AVX2. Para Linux (experimental), consulta la sección [Linux](#linux-experimental).
- Una GPU y un controlador de Direct3D 12 con enhanced barriers, Shader Model 6.6, Resource Binding Tier 3 y oleadas de 32 carriles. El trazado de rayos por hardware necesita DXR.
- En Windows, Microsoft Direct3D 12 Agility SDK 1.620.2 junto al ejecutable. El launcher lo instala y también ofrece DLSS, FidelityFX, Streamline y SDL3 para las funciones que uses.

## Inicio rápido

**Instalador.** Descarga `ORION-Setup.exe` y `SHA256SUMS.txt` de la misma versión. Compara el hash con `Get-FileHash -Algorithm SHA256 .\ORION-Setup.exe` antes de ejecutarlo. Se instala solo para tu usuario, de forma predeterminada en `%LOCALAPPDATA%\ORION`; puedes elegir otra carpeta exclusiva. Al desinstalar se quitan los archivos instalados y se conservan tus ajustes, partidas y cachés. El instalador y el desinstalador están en español; `/LANG=1033` los muestra en inglés.

**Portátil.** Descarga `orion-win64.zip` y `SHA256SUMS.txt` de la misma versión, compara el hash con `Get-FileHash -Algorithm SHA256 .\orion-win64.zip` y extrae el ZIP en una carpeta con permiso de escritura, fuera de la carpeta del juego. Para guardar los ajustes del launcher junto al ejecutable, crea un archivo vacío llamado `orion-portable.txt` al lado de `orion-launcher.exe` antes del primer inicio.

**Idioma.** El launcher empieza en español. En **Ajustes → Launcher → Idioma del launcher** puedes elegir otro de los 14 idiomas o **Predeterminado del sistema**. El juego tiene su propio ajuste de textos y subtítulos.

### El launcher

Mantén `orion-launcher.exe` junto a `orion.exe`.

1. Elige la carpeta del juego en **Ajustes → Launcher → Carpetas**. Allí también puedes cambiar las rutas de partidas, ajustes y caché de sombreadores.
2. El launcher instala por sí solo los componentes recomendados para tu GPU. En **Sistema → Componentes** puedes instalar los opcionales o usar **Reparar** si alguno no pasa la verificación. Para administrarlos tú, desactiva **Instalar componentes de ejecución automáticamente** en **Ajustes → Launcher**.
3. En **Ajustes → Gráficos**, elige un **Perfil de consola** y un **Preajuste de calidad gráfica**. **Automático** elige el nivel para tu PC. **Deshacer** restaura solo lo que cambió tu última elección en esta sesión.
4. Ajusta la resolución, el HDR y el límite de FPS en **Ajustes → Pantalla**. Cambia las teclas en **Ajustes → Controles → Asignación de teclas**. Los cambios se guardan solos. Presiona **Jugar**.

Si falta Microsoft Edge WebView2 Runtime, instala o repara «Evergreen Runtime» y vuelve a abrir el launcher. La línea de comandos de `orion.exe` funciona sin WebView2.

Para ver los videos de apertura, desactiva **Ajustes → Juego → Omitir videos de introducción**.

**Cambiar de versión.** **Buscar actualizaciones** y **Otras versiones**, en **Ajustes → Launcher → Versión de Orion**, instalan otra versión publicada sobre la actual. También puedes ejecutar su `ORION-Setup.exe` en la misma carpeta o extraer su ZIP. Los archivos del juego, las partidas y las cachés se conservan. Una versión anterior puede ignorar ajustes nuevos: guarda una copia de los tuyos. Si una actualización no logra abrirse dos veces seguidas, el siguiente inicio ofrece volver a la versión que reemplazó.

### Controles de PlayStation y mouse

- Con varios controles conectados, **Auto** busca entradas duplicadas de programas de remapeo. Esto puede retrasar unos 16 ms los botones de PlayStation.
- Si un control de PlayStation no responde, instala **SDL3** en **Sistema → Componentes**, elige **SDL** en **Ajustes → Controles → Entrada de PlayStation** y reinicia el juego.
- Para mouse con frecuencia de sondeo alta (8 kHz), prueba `LARP_MOUSE_RAW_BATCH=1`. `LARP_HIDE_PAD_CURSOR=1` oculta el puntero al usar el control.
- Puedes editar `bindings.ini` mientras juegas: el juego vuelve a leer los cambios guardados.

## Dentro del juego

- **F9** cambia el panel de rendimiento: simple, completo y desactivado. Muestra los FPS y el tiempo de fotograma. La vista completa grafica los últimos 120 fotogramas y marca los tirones con su duración.
- **F10** abre el menú de ajustes: **Gráficos**, **Pantalla**, **Controles**, **Teclas**, **DualSense**, **Control** y **Avanzado**. Usa el mouse, Tab y las flechas, o los botones superiores y la cruceta del control. El panel de información indica cuándo se aplica cada cambio. La resolución se elige en el launcher antes de jugar.
- Para restaurar un ajuste, elige **Restablecer**, presiona Supr o usa X en el control. Un punto naranja marca los valores distintos del predeterminado.
- **F11** descarta el aviso de rendimiento. **F7** cambia entre primera y tercera persona. **F5** usa los controles a pie de forma temporal. **F6** bloquea o libera el cursor. **F8** cambia el centrado de la cámara en vehículos. `[` y `]` ajustan la sensibilidad al apuntar. `Alt+Enter` alterna la pantalla completa sin bordes.

**Corrección de lluvia** está activada en la versión 1.0.2.1 del juego. Restaura la lluvia que falta en el modo libre y no cambia el clima de misiones y cinemáticas. Se desactiva en **Ajustes → Juego → Correcciones** o con `LARP_RAIN_FIX=0`.

**Pantalla del juego** (Windows) elige el monitor en **Ajustes → Pantalla → Pantalla**. El juego recuerda la última pantalla y la posición y el tamaño de la ventana. `LARP_WINDOW_MEMORY=0` desactiva esa memoria. El HDR se elige al iniciar: reinicia el juego al pasar a una pantalla con HDR distinto.

**Ritmo de fotogramas estable** reparte los fotogramas de manera uniforme cuando el juego no llega al límite de FPS. Está activado y puede añadir un poco de retraso de entrada.

En **F10 → Pantalla → Paneles** están:

- **Tecla del panel** y **Tamaño del panel** (de 75% a 200%).
- **Posición del panel**, en cualquier esquina.
- **Tamaño de este menú** (de 75% a 115%) y **Opacidad de los paneles** (de 40% a 100%).
- **Alertas de rendimiento**: **Automático** avisa solo si algo baja tus FPS, **Siempre** muestra qué los limita y **Desactivado** quita los avisos.

### Primera persona

En la versión 1.0.2.1 del juego, activa **Vista en primera persona** en **F10 → Pantalla → Cámara** o en **Ajustes → Juego → Cámara**. **F7** cambia de vista. **Campo de visión en primera persona** fija el ángulo horizontal en 16:9, de 70° a 120°.

### HDR

Activa el HDR en Windows y **HDR** en **Ajustes → Pantalla**, y reinicia el juego. Los cuatro controles están ahí y en **F10 → Pantalla → Brillo y HDR**:

- **Brillo máximo**: las luces más intensas. Usa el valor de tu pantalla, de 400 a 4000 nits. El predeterminado es 1000.
- **Nivel de negro**: la profundidad de las sombras. Un valor menor da negros más profundos.
- **Brillo de la imagen**: el brillo general, dentro del límite máximo.
- **Brillo de la interfaz**: el HUD, los menús y los paneles, de 80 a 500 nits. El predeterminado es 150.

Si la imagen empieza oscura, cambia **Brillo de la imagen** en F10 y regrésalo a su valor.

### Efectos

En **Ajustes → Gráficos → Efectos** y en **F10 → Gráficos → Efectos**:

- **Desenfoque de movimiento**: el de la cámara y los objetos.
- **Profundidad de campo**: al desactivarla, todo queda enfocado.
- **Filtro de color**: reduce el tono amarillo de la imagen, de 0% a 100%. Se aplica al momento.
- **Viñeta**: oscurece las esquinas. Desactivarla prepara de nuevo unos 13 sombreadores en el siguiente inicio.
- **Viñeta al apuntar y acelerar**: oscurece las esquinas al apuntar o conducir rápido.
- **Bordes oscuros**: oscurece los bordes. Actívalos si ves bloques en ellos.
- **Distorsión por calor**: el temblor del aire sobre superficies calientes.

### Modo foto

La acción de captura del modo foto guarda un PNG SDR a tamaño completo en la carpeta `screenshots`, dentro de la carpeta de datos de Orion. `orion.exe config` muestra dónde está.

## Reescalado y generación de fotogramas

El reescalado predeterminado es el del propio juego (TAAU): a 1920×1080 dibuja a 1280×720. Con DLSS, FSR o XeSS, **Auto** usa **Calidad** en Series S y **Rendimiento** en Series X. El launcher muestra junto a cada modo la resolución de entrada, y F9 la que el juego usa de verdad. **Preajuste de DLSS SR** corresponde a Super Resolution y **Preajuste de DLSS RR** a Ray Reconstruction.

- **DLSS Frame Generation en RTX 20/30/40/50.** El launcher integra [Universal MFG-Unlocker v1.7.3](https://github.com/dashdogy/MFG-Unlocker) junto a NVIDIA Streamline. Elige DLSS como generador y de 2x a 4x. Procede del proyecto original y Orion no lo ha probado.
- **XeSS.** Instala **Intel XeSS** en **Sistema → Componentes**, pon **Generación de fotogramas** en 2x y elige **XeSS** en **Generador de fotogramas**. Reinicia el juego.
- **FSR** sirve como reescalado y como generador de fotogramas.
- **DLSS 5 Neural Rendering** es experimental y está desactivado. Necesita Windows, un reescalado activo y un controlador de NVIDIA reciente. Las RTX 50 usan un modelo firmado por NVIDIA; las RTX 20/30/40 pueden usar la alternativa openNR, verificada por SHA-256, con el controlador 610.88 o posterior. Orion no lo ha probado.

La generación de fotogramas no reduce el retraso de entrada: actívala solo si el juego ya mantiene una buena cantidad de FPS reales.

## Recomendaciones para la PC y partidas

**Sistema → Estado → Recomendaciones para la PC** revisa el archivo de paginación, la GPU en uso, el controlador, la caché de sombreadores de NVIDIA, la programación de GPU por hardware, los archivos del juego, los programas de remapeo, las superposiciones, la RAM, el espacio en disco y la VRAM. Los cambios de paginación y de programación de GPU piden permiso de administrador y reinicio.

Para jugar con partidas de otra carpeta, abre **Partidas**. **Usar esta carpeta** cambia a ella sin copiar nada. **Importar** las copia, y solo si tu carpeta actual no tiene partidas.

## Mods

Abre **Mods → Carpetas** y elige **Abrir carpeta**. Copia ahí archivos `.dll` o `.asi` de confianza, o añade un ZIP desde la página de mods: lo que agrega queda desactivado y nunca reemplaza un archivo. Los mods pueden leer tus archivos y ejecutar código en tu PC.

**Nuevo perfil** empieza con todo desactivado. Un perfil recuerda los mods nativos, el cargador VISE, sus plugins y sus scripts. Los scripts Luau necesitan VISE y `vise-luau.asi`. Si un cambio se interrumpe, usa **Restaurar perfil de mods**. Al eliminar un perfil se vuelve al **Predeterminado** y los archivos se conservan.

Cierra el juego antes de activar o desactivar mods y revisa **Sistema → Registros** si alguno falla. Con la línea de comandos, `LARP_MODS_DIR` agrega una carpeta y `LARP_NO_MODS=1` desactiva los mods nativos.

## Pantallas ultraanchas

En **Ajustes → Pantalla**, **Relación de aspecto** filtra las resoluciones por 16:9, 16:10, 21:9, 32:9, 3:2 o 4:3. Orion aplica solo los ajustes de aspecto e interfaz gracias a [VI-Ultrawide](https://github.com/outcome/VI-Ultrawide), de **outcome**, integrado en `orion.exe`.

Para un campo de visión o un HUD personalizados, deja **Resolución** en **Auto** y activa **Opciones de pantalla ultraancha (uw-options.ini)**. El primer inicio crea `ultrawide\uw-options.ini` junto a `orion.exe`, donde puedes cambiar `res_x`, `res_y`, `fov_scale`, `hud_scale` y `disable_upscaling`.

## Teclado y mouse

En **F10 → Controles** están la sensibilidad, la conducción, las **Teclas extra de PC** y los **Iconos de botones**. En **F10 → Teclas**, selecciona la tecla de una acción y presiona la nueva. Esc cancela y Supr la borra.

- De forma predeterminada: **Shift** para correr, **Espacio** para saltar o usar el freno de mano, **Ctrl** para agacharse, **N** para el claxon y **Enter** para confirmar en los menús.
- Teclas extra de PC: **H** para las luces, **G** para lanzar rápido o detonar, **X** para cambiar de hombro, **Ctrl** para lanzarse y el botón derecho del mouse para apuntar desde un vehículo sin frenar.
- Para correr sin presionar varias veces, asigna **Shift** a **Correr automático** en **F10 → Teclas** y elige **Toques** en **F10 → Controles → Forma de correr**.

**Presión parcial de los gatillos.** Mantén **U** para LT u **O** para RT; empiezan en 50%. Con **U**, **7** baja y **8** sube la presión. Con **O**, **9** baja y **0** sube. Usa los números de la fila superior. Si el minijuego no detecta las teclas, mantén también **Alt**.

**Caminar despacio.** Agrega `Walk = LAlt` a `bindings.ini` y mantén **Alt izquierdo**. `WalkScale` fija la velocidad, de 0.1 a 1.0.

**Aceleración gradual** está desactivada. Actívala en **F10 → Controles → Conducción** o con `GasRiseMs` y `GasFallMs` en `bindings.ini`, en milisegundos (de 0 a 5000).

**Aeronaves.** **W/S** controlan la potencia, **Shift/Ctrl** el cabeceo, **Q/E** la guiñada y **G** el tren de aterrizaje. Para una distribución clásica de vuelo en PC, activa **Guiñada con L1/R1** en **F10 → Controles → Aeronaves** y edita `bindings.ini`:

```ini
AircraftYawLeft = A
AircraftYawRight = D
AircraftPitchForward = Num8
AircraftPitchBack = Num5
AircraftRollLeft = Num4
AircraftRollRight = Num6
AircraftFire = Space
AircraftGear = G
```

`Num4` es el teclado numérico (con Bloq Num activado) y `4` es la fila superior. Sin teclado numérico, activa **Vuelo sin teclado numérico**.

## Línea de comandos

Abre PowerShell en la carpeta extraída. `orion.exe --help` muestra los comandos en español. Este ejemplo descarga los componentes e inicia el juego:

```powershell
.\scripts\get-runtimes.ps1 -Components D3D12,DLSS,Streamline,MFG,FSR,SDL3
$env:LARP_DLSS_PATH = Join-Path $PWD.Path 'dlss'
$env:LARP_STREAMLINE_DIR = Join-Path $PWD.Path 'streamline'
$env:LARP_MFG_UNLOCKER = Join-Path $PWD.Path 'mfg\MFGUnlocker.dll'
$env:LARP_FSR_PATH = Join-Path $PWD.Path 'fsr'
$env:LARP_RESOLUTION = '1920x1080'
$env:LARP_FRAME_RATE = '60'
.\orion.exe run 'F:\Games\Xbox Series Title\game_scarlett_master.exe' --execute --console series-s
```

`.\orion.exe config` muestra las carpetas de datos y de caché. En Windows son `%LOCALAPPDATA%\larp\data` y `%LOCALAPPDATA%\larp\cache`: el nombre original se conserva para no perder partidas ni cachés. Si hay una carpeta `data` o `cache` junto a `orion.exe`, se usa esa. `LARP_DATA_DIR` y `LARP_CACHE_DIR` eligen otras.

`LARP_LANG` fija el idioma de los paneles F9 y F10. Sin ella se muestran en español de México.

### Preparar los sombreadores antes de jugar

El launcher lo hace en **Ajustes → Avanzado → Preparación de sombreadores**: **Completo** prepara todo, **Equilibrado** prepara los de cálculo y los gráficos ya usados, y **Rápido** solo los traduce. Desde la consola:

```powershell
.\orion.exe prepare-shaders 'F:\Games\Xbox Series Title' --prepare-mode full
```

Conserva la caché de sombreadores al actualizar. El primer inicio de una versión nueva puede tardar más.

## Si algo falla

1. Lee el aviso del launcher: indica la causa conocida y qué hacer. Después de un cierre inesperado, el launcher ofrece los últimos ajustes que funcionaron.
2. Revisa **Sistema → Estado** y **Sistema → Registros**. **Abrir carpeta de registros** contiene `launcher.log`. Los registros están en inglés técnico para poder buscarlos y compararlos. Revisa las rutas personales antes de compartirlos.
3. Si la GPU falla de forma repetida, activa **Ajustes → Avanzado → Detalles de fallos de la GPU**, reproduce el fallo y desactívalo después.
4. Actualiza el controlador de gráficos, cierra superposiciones y programas pesados, y prueba sin mods y sin generación de fotogramas.

Las variables de entorno para diagnosticar fotogramas largos y las reglas de Reflex están en [README.md](README.md#diagnosing-long-frames).

## Linux (experimental)

Orion no lo ha probado. Instala GTK 3 y WebKitGTK 4.1, además de Bash, curl, cabextract, [umu-launcher](https://github.com/Open-Wine-Components/umu-launcher) y un [GE-Proton](https://github.com/GloriousEggroll/proton-ge-custom) reciente.

1. Descarga `orion-linux-x86_64.tar.gz` y `SHA256SUMS.txt`, compara el resultado de `sha256sum` y extrae el archivo en una carpeta nueva de un sistema de archivos de Linux.
2. Ejecuta `./orion-launcher` dentro de la carpeta `orion`.
3. Elige el juego. En **Sistema**, selecciona Proton o un prefijo de Wine y presiona **Comprobar configuración**. Si falta el compilador, usa **Instalar compilador de sombreadores…**.
4. Usa **Preparar sombreadores** antes de la primera sesión y empieza con Series S y sin generación de fotogramas.

Las partidas van a `~/.local/share/orion/data` y la caché a `~/.cache/orion`. Las actualizaciones son manuales: extrae la versión nueva en otra carpeta. La guía detallada, en inglés, es [linux/README.md](linux/README.md).

## Licencia y créditos

VODKA, y Orion con él, se distribuyen bajo **GPL-3.0-or-later**. Consulta [LICENSE](LICENSE) y la carpeta `licenses/`, con los avisos de terceros, que se conservan en su idioma original. Quien publique una versión debe ofrecer también el código fuente completo de esa misma versión sin costo adicional.

Orion existe gracias al trabajo de **skuza** y quienes contribuyen a VODKA, de **VIctory** (Marvisak), **larp (CNF build)** y **larpcity/larp**, **Darner** (TrustNo1), **VI-Ultrawide** (outcome), **Universal MFG-Unlocker** (dashdogy), **larp-more-better**, **VIPT** (noasden), **LarpCeption**, **GIMZZY**, **OceanDrive** (SpaYco), **Clancy** (ka1qux), **MiniXS**, **Boxon**, **dualsense-ps5-parity** (Chris346logo), **twinsticks** y muchas otras personas. La lista completa, con enlaces y lo que aportó cada quien, está en [README.md](README.md#license-and-credits).
