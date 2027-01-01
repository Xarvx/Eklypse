# Arquitectura de Eklypse

La regla que decide casi todo: mientras juegas, Eklypse tiene que gastar lo menos posible.

## Mapa

| Pieza | Carpeta | Depende del sistema |
| --- | --- | --- |
| Perfiles, ajustes, temas, paleta, mensajes, textos | `crates/core` | No |
| Escribir, leer y recortar MP4 | `crates/mp4` | No |
| Detectar juegos y conseguir carátulas | `crates/games` | Solo `win/` |
| Captura, compresión, sonido y búfer | `crates/recorder` | Solo `win/` |
| Ventana | `crates/ui` | Solo `player.rs` y `sys.rs` |
| Ejecutable, bandeja, atajos y avisos | `crates/app` | Solo `win/` |

Para Linux hay que escribir otra carpeta como `win/` en `recorder`, `games` y `app`. Lo demás ya compila allí.

## Un ejecutable, varios procesos

- **Central.** Siempre vivo. Bandeja, atajos, avisos y detección. No carga ninguna API gráfica.
- **Grabador** (`--recorder`). Existe mientras hay un juego. Al cerrarlo, toda su memoria vuelve al sistema, incluida la de los controladores de vídeo.
- **Ventana** (`--ui`). Existe mientras está abierta.
- **Biblioteca** (`--library`). Busca juegos o prepara una carátula, y termina.
- **Captura de pantalla** (`--shot`). Hace una y termina.

Se hablan en JSON por líneas a través de la entrada y salida estándar (`core::protocol`). Solo el central escribe la configuración, y solo la ventana, las carpetas y títulos de los clips. Si un hijo falla, el central sigue.

Las decisiones del central están en `app/src/brain.rs` y no llaman al sistema: entran hechos y salen encargos. Por eso se pueden probar sin abrir una ventana.

## Detección

Windows avisa al central cuando cambia la ventana en primer plano (`SetWinEventHook`). No hay sondeo, salvo con un juego abierto y en segundo plano: entonces se mira además cada 1,5 s, por si el aviso de la vuelta no llegara. Con la ruta del programa se mira, por este orden:

1. Los juegos que has añadido a mano.
2. Lo instalado con cada tienda, leyendo los mismos archivos y claves que sus lanzadores. De Epic, el diario de instalaciones y el catálogo que ya ha descargado; nada de la cuenta.
3. Una lista corta de juegos conocidos sin tienda.
4. El motor, por los archivos que acompañan al ejecutable.

No se inyecta código ni se lee memoria ajena.

## Captura

1. **Imagen.** En Windows 10, DXGI Desktop Duplication, porque Windows Graphics Capture dibuja allí un borde amarillo que no se puede quitar. En Windows 11, Windows Graphics Capture. Con la pantalla entera, la captura se detiene si el juego pierde el primer plano: si no, el clip enseñaría otras ventanas. Mientras tanto se repite la última imagen, oscurecida y con un aviso, y el sonido sigue. Lo comprueba el propio grabador en cada imagen, porque un aviso llegaría tarde, y al volver espera un tercio de segundo a que Windows acabe de retirar la otra. Si se elige grabar todo el escritorio no hay nada que esconder, y no se detiene.
2. **Color.** El procesador de vídeo de D3D11 escala, pone encima el cursor y los controles, y pasa a NV12. Todo en una pasada y dentro de la GPU.
3. **Compresión.** El codificador por hardware de Media Foundation, en la GPU a la que está conectada la pantalla. En un portátil híbrido trabaja la integrada y la del juego queda libre.
4. **Sonido.** WASAPI. El juego, el micrófono y cada programa encendido se escuchan por separado, se colocan en el instante en que sonaron y se mezclan por tandas de 80 ms. Lo que se oye puede cambiar a mitad de partida sin perder lo grabado.
5. **Búfer.** Paquetes ya comprimidos en bloques de 1 MiB que se reutilizan. Si la duración elegida pide demasiada memoria, va a un archivo temporal.
6. **Guardar.** Un MP4 propio, sin recodificar y con el índice delante, para que se pueda ver mientras se sube.

Un solo hilo mueve el vídeo. Aprende el ritmo del juego para despertar justo después de cada imagen y mirar lo menos posible. Eso lo decide `recorder/src/cadence.rs`, que no llama al sistema y se puede probar.

### Con el juego en segundo plano

La última imagen que entró en el codificador se queda en la GPU. Encima se pinta una vez el velo con el aviso, y el resultado se comprime al ritmo de siempre: como no cambia, cada imagen ocupa casi nada. Si no hay una grabación larga en marcha, al llenar medio clip se para, para que una ausencia larga no eche del búfer lo que jugaste antes. No se hace si la ventana del juego ya no existe.

### Los controles dibujados

`core/src/controls.rs` dibuja el teclado, el ratón y el mando sin llamar al sistema. Cada pieza se pinta una vez, en reposo y encendida, y enseñar una tecla pulsada es copiar unos pocos píxeles. Solo esos trozos suben a la GPU. La vista previa de los ajustes usa el mismo dibujo.

Las teclas y el ratón llegan por Raw Input (`recorder/src/win/hands.rs`). Windows manda una copia de lo que se pulsa y nadie espera por ella, al revés que con un gancho. Solo se pide mientras se captura y hay un juego delante, y lo pulsado se olvida en cuanto se ha dibujado. El mando se lee con XInput.

Las teclas se reconocen por su sitio y no por su letra, así que la W de un teclado francés sigue siendo la de avanzar. La letra que se pinta es la del idioma que tenga puesto el juego.

Con el clip doble, cada imagen se convierte y se comprime dos veces, una con los controles y otra sin ellos. Los dos vídeos van al mismo búfer con un solo sonido, y al guardar cada archivo se lleva el suyo.

### Qué se escucha de cada programa

Si todo está encendido y al mismo volumen, que es como viene de fábrica, basta con escuchar los altavoces. Los predeterminados y cualquier otro por el que suene algo: mucha gente oye las llamadas por unos cascos y el juego por otros. Se dejan fuera los que usa un mezclador virtual para repetir lo que ya se oye, que darían eco. En cuanto algo se aparta de los demás, se escucha uno por uno cada programa que suene, menos los apagados.

Muchos se reparten en varios procesos y el que suena no es el que se ve. Windows deja escuchar un proceso con todo lo que cuelga de él, así que se busca el que está arriba del todo. Si ese programa ha abierto el juego, como hacen las tiendas, se escuchan solo sus procesos que suenan: con él entero, el juego se oiría dos veces.

### Las llamadas

Al escuchar un proceso, Windows entrega en silencio todo lo que este marque como «comunicaciones». Es justo lo que hacen los programas de llamadas, así que de ellos no llegaría nada. Donde sí está la llamada es en lo que sale por los altavoces, revuelta con lo demás.

De modo que se saca por descarte. Mientras haya una llamada se escuchan también esos altavoces y cada programa que suene por ellos, aunque esté apagado, y a lo primero se le resta lo segundo. Todo viene del mismo motor de audio y coincide muestra a muestra: de lo restado no queda ni rastro.

1. `recorder/src/win/scout.rs` compara lo que llega de cada programa elegido con lo que marca su medidor en el mezclador de Windows. Si suena y no llega, es que está en una llamada.
2. `recorder/src/split.rs` averigua qué muestra de cada flujo corresponde a cuál de la salida. Cada programa tiene su propio desfase, que cambia al abrir el flujo y luego ya no se mueve. Se busca comparando los cambios bruscos de las dos ondas, y vale aunque la voz suene mucho más. Mientras tanto se retiene el sonido, sin perderlo.
3. Si no hay forma de encajarlos, por ejemplo con altavoces que no van a 48 kHz, se graba todo lo que salga por ellos y se calla lo que ya iba dentro. Nada suena dos veces.

`split.rs` no llama al sistema: se prueba con un motor de audio de mentira que se equivoca en lo mismo que el de verdad.

### Lo que Windows no cuenta

- `AcquireNextFrame` bloquea la GPU para todo el proceso mientras espera. Si se le deja esperar, el codificador se queda sin sitio y el clip va a tirones. Se llama sin espera y se duerme fuera.
- Del sonido de un proceso se guardan 30 ms, se pida lo que se pida. Hay que leerlo cada 15.
- Parar dos veces seguidas ese sonido lo deja mudo para siempre, sin dar error.
- Y si se para una vez y se reanuda, primero sale lo viejo que quedaba en cola y todo lo demás llega ya 25 ms tarde. Por eso en las pausas se cierra y se vuelve a abrir, que cuesta un milisegundo.
- El mismo proceso no se puede escuchar dos veces a la vez desde el mismo programa: el segundo intento da «error catastrófico».
- Se puede escuchar a todos los procesos de golpe, pero dentro de ese flujo cada uno va con un desfase distinto. Para restarlos hay que pedirlos de uno en uno.
- Si los altavoces no tienen volumen propio, lo que se escucha de ellos ya viene bajado, y corrido 64 muestras.
- Con varias pistas de sonido, el reproductor de Windows hace sonar la última y los demás la primera. La mezcla va en las dos puntas del índice, sin copiar los datos.

## Aviso sobre el juego

Una ventana pintada por software que no recibe clics ni foco. `SetWindowDisplayAffinity` la excluye de las capturas. En Windows 10 eso tiene dos condiciones que no están documentadas juntas: no sirve con `UpdateLayeredWindow`, y hay que fijar la opacidad antes de pedir la exclusión.

## Diseño

- El búfer es un círculo y el clip es una línea. El dial es un eclipse: la carátula es el sol y cada rayo de la corona es un segundo, tan largo como fuerte sonó. La luna solo pasa por delante al cambiar de juego, y mientras la tapa entera se cambia la carátula. Al guardar, la corona se desenrolla y se convierte en la tira de sonido del clip.
- El fondo toma el tono del juego. El negro puro queda para la luna y el vídeo.
- La paleta sale de la carátula en `core/src/palette.rs` y se corrige hasta que el texto se lee bien sobre ella.
- La letra es Bahnschrift, que viene con Windows y no se redistribuye.
- Las animaciones responden a cambios. En reposo la ventana no repinta.

## Cambiar un clip

Recortar copia los datos comprimidos (`mp4/src/trim.rs`). Si además cambia el volumen, `recorder/src/win/remix.rs` rehace solo el sonido que haga falta. La primera pista es siempre la mezcla y las demás, lo que lleva dentro: mientras todas estén parejas se baja o sube la mezcla, y si no, se vuelve a hacer sumándolas. Una pista a cero se quita del archivo.

Para oírlo antes de guardar, el reproductor de Windows se queda en silencio y esa misma mezcla suena por su cuenta, siguiendo a la imagen. Solo ocurre si hace falta: un volumen normal lo pone el propio reproductor.

Al guardar en el mismo sitio, el clip completo se aparta a `.recuperables`, dentro de su carpeta, y `core/src/recovery.rs` apunta de dónde salió. Cada recorte sabe qué trozo es de qué clip, así que solo desde él se ofrece recuperarlo. El central borra al arrancar los que han cumplido, y la ventana al abrirse. Solo se borra lo que está en una carpeta con ese nombre y tiene su apunte. Con la recuperación apagada, el completo va a la papelera de Windows.

## Datos

En `%APPDATA%\Eklypse`: `settings.toml` y una carpeta por perfil con `profile.toml` y su imagen. Exportar un perfil es copiar su carpeta. Las carátulas y miniaturas van a `%LOCALAPPDATA%\Eklypse` y se pueden borrar. Si junto al ejecutable hay una carpeta `eklypse-data`, todo se guarda en ella y Eklypse es portátil. La variable `EKLYPSE_HOME` elige cualquier otra.

Los archivos se pueden editar a mano, así que cada valor se lleva a un rango válido al leerlo. Se escriben en otro archivo que luego ocupa el sitio del bueno, y se conserva el anterior: si uno aparece roto, se lee ese.

Las carpetas, los títulos y los favoritos están en `library.json`. Una carpeta de Eklypse no mueve nada en el disco. Un título sí cambia el nombre del archivo, pero un clip se reconoce por lo que lleva dentro y no por cómo se llama.

Al abrir una versión distinta se copia antes la configuración a `backups\<versión>`.

## Instalar y actualizar

El instalador es el propio ejecutable con otro nombre. Si se llama `…Setup.exe`, o se abre con `--install`, enseña `ui/src/setup.rs` y `app/src/win/install.rs` hace el trabajo: copia, accesos directos y entrada en las aplicaciones de Windows, todo del usuario. `--uninstall` hace lo contrario. Con `--quiet` ninguno pregunta.

Al abrirse, la ventana consulta en GitHub la última versión publicada. La descarga va a la caché y solo vale si coincide con la huella SHA-256 que da GitHub. Entonces el central cierra lo que esté en marcha, aparta su propio ejecutable, que Windows deja mover pero no borrar, pone el nuevo y lo abre. Si algo falla, el de antes sigue en su sitio.

## Para desarrollar

```powershell
cargo test --workspace
cargo run -- --demo                                   # la ventana con datos inventados
cargo run -- --demo editor --shot editor.png          # una captura de una página
cargo run -- --demo games --film carpeta              # sus animaciones, fotograma a fotograma
cargo run --release -p eklypse-recorder --example banco # graba una ventana de prueba y comprueba el clip
cargo run -p eklypse-core --example marca             # vuelve a dibujar el icono
python scripts/licencias.py                           # al cambiar dependencias
```

El banco explica sus opciones al principio de su archivo. Con ellas comprueba las llamadas, el juego en segundo plano, los programas apagados, los controles, el clip doble o el escritorio.

`EKLYPSE_LOG=1` añade detalle al registro.

## Publicación

- Capturas solo con el modo de demostración.
- Los ejecutables se compilan en GitHub Actions al subir una etiqueta `v*`, para que no lleven rutas de nadie. La versión queda en borrador hasta revisarla.
