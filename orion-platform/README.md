# Orion platform

Código propio de Orion, escrito desde cero. No comparte código con el motor heredado de la carpeta superior ni depende de él. Licencia: MIT o Apache-2.0. Dependencias externas: `serde`, `serde_json` y `windows` (todas MIT o Apache-2.0).

Orion platform ejecuta **programas invitados**: módulos PE32+ que no importan nada del sistema, solo los 42 servicios de Orion (`orion_abi.dll`). El motor los carga, les da memoria, hilos, archivos, entrada, audio, gráficos y red local, contiene sus fallos y deja un informe de lo ocurrido.

## Compilar, instalar, usar

```
.\build.ps1                                   compila, pasa las pruebas, empaqueta y genera target\dist\OrionSetup.exe
target\dist\OrionSetup.exe                    instalador de Windows: instala, actualiza y desinstala para el usuario actual
```

Tras instalar, Orion se abre desde el menú Inicio (`orion-desktop.exe`): biblioteca, monitor, registros, equipo, diagnóstico y ajustes. Guía breve en `LEEME.txt`.

```
orion run guests\render.dll                   ejecuta un invitado con la configuración que deduce del hardware
orion run MODULO --report r.json --status s.json --capture cuadro.bmp --timeout 60
orion monitor s.json                          sigue en vivo un invitado en marcha
orion config                                  muestra la configuración elegida y el motivo de cada valor
orion info MODULO                             mapea un módulo y lo describe sin ejecutarlo
orion-lab run --repeat 3 --profile profiles\lab-baseline.json --out runs\a
orion-lab compare runs\a runs\b
```

Códigos de salida de `orion run`: 0 el invitado devolvió 0, 10 devolvió otro valor, 11 abortó, 12 fallo contenido, 13 tiempo agotado, 14 módulo rechazado, 2 error de uso.

## Piezas

| Crate | Qué hace |
|---|---|
| `orion-abi` | El contrato con el invitado: versión, códigos de estado, estructuras y el formato del flujo de comandos gráficos |
| `orion-loader` | Mapea PE32+ a mano: cabeceras, secciones, relocalizaciones, importaciones solo hacia servicios de Orion, protecciones por sección |
| `orion-core` | Memoria con presupuesto, tabla de handles, sistema de archivos con montajes, caché en disco con suma de comprobación, estadísticas de cuadros, registro, configuración automática, grupo de hilos de trabajo, diagnóstico de cuellos de botella |
| `orion-gfx` | Direct3D 12: validación y traducción del flujo de comandos, compilación de shaders, caché persistente de shaders y pipelines, presupuesto de memoria de tarjeta, presentación con o sin sincronía vertical, captura, diagnóstico de pérdida de dispositivo |
| `orion-audio` | Salida de audio por el dispositivo real, o un dispositivo silencioso temporizado |
| `orion-input` | Mandos, teclado y entrada guionizada para pruebas |
| `orion-runtime` | Une todo: tabla de servicios, hilos del invitado, contención de fallos, vigilante de tiempo, aislamiento por Job, estado en vivo, informe |
| `orion-hw`, `orion-profile` | Detección de hardware y perfiles de requisitos como datos |
| `orion-lab`, `orion-autolab` | Laboratorio: 14 pruebas, 6 de ellas arrancan el motor real con invitados propios |
| `guests/` | SDK del invitado y seis programas propios: `hello`, `suite`, `render`, `fault`, `rogue`, `future` |



## Método del laboratorio

- Una ejecución es el baseline. Se cambia una sola variable, se ejecuta otra y se comparan.
- `compare` llama «dentro del ruido» a todo cambio menor que la variación entre repeticiones.
- Si la CPU, los adaptadores o el driver difieren, lo avisa: la diferencia no es atribuible al software.
