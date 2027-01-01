<p align="center"><img src="assets/eklypse.png" width="150" alt=""></p>
<h1 align="center">Eklypse</h1>
<p align="center">Guarda los últimos segundos de tu partida sin que el juego lo note.</p>
<p align="center"><a href="README.en.md">English</a></p>

![Inicio de Eklypse mientras se captura un juego](docs/capturas/inicio.png)

Eklypse reconoce el juego que abres y va guardando en memoria los últimos segundos. Cuando pasa algo bueno, pulsas **Alt+F8** y ya tienes el clip. Está escrito en Rust para Windows 10 y 11.


## Qué hace

- **Detecta los juegos solo.** Lee lo instalado con Steam, Epic, GOG, Xbox y otras tiendas, y reconoce los demás por su motor. También puedes añadirlos a mano.
- **Se viste con cada juego.** Saca los colores de la carátula y tiñe la ventana con ellos. Si prefieres los tuyos, hay ocho parejas de colores fijos y puedes elegir cualquier otro.
- **Clips y grabaciones largas.** De 5 segundos a 10 minutos hacia atrás, o grabación sin límite con **Alt+F7**.
- **Capturas de pantalla.** Con **Alt+F6**, sobre el juego. Si quieres el atajo siempre a mano, se activa también fuera de los juegos.
- **Clips fáciles de encontrar.** Ponles título, repártelos en carpetas y busca por juego, fecha, duración o tipo. Una tecla te devuelve al último que viste.
- **Un visor cómodo.** Pasa de un clip a otro sin volver al listado, a pantalla completa si quieres, y con un deslizador que no toca el recorte.
- **Tus controles en el vídeo.** El teclado, el ratón o el mando, dibujados en una esquina y encendiéndose según los usas. Si quieres, cada vez se guarda también el mismo clip sin ellos.
- **Tú eliges qué se oye.** De fábrica se oye todo lo que suene, también las llamadas. El juego, tu voz y cada programa, como el de las llamadas o el de la música, con su interruptor y su volumen. Lo encendido se oye y lo apagado no, aunque esté sonando. Se cambia a mitad de partida, y cada cosa puede ir también en su propia pista para editarla después.
- **El juego o todo el escritorio.** Para grabar otra cosa, cambia a la pantalla entera. Al cerrar Eklypse vuelve a los juegos, salvo que le pidas que se quede así.
- **Recorta sin perder calidad.** El editor corta el vídeo sin volver a codificarlo. Guarda el cambio en el mismo clip o en una copia.
- **Si recortas de más, vuelve atrás.** El clip completo se guarda 7 días y se recupera desde el propio recorte. Puedes cambiar el plazo o apagarlo.
- **Sube o baja el sonido de un clip ya hecho.** Entero o, si lo grabaste con cada cosa en su pista, pista por pista: el juego, tu voz, la llamada.
- **Salir del juego no corta la grabación.** Se queda su última imagen con un aviso encima, el sonido sigue y tus otras ventanas no salen.
- **Perfiles locales.** Cada uno guarda su calidad, atajos, aspecto y carpeta, y tiene un emblema que dibujas tú. Un juego puede activar el suyo al abrirse.
- **Animaciones a tu gusto.** Se apagan por familias, se aceleran o siguen lo que diga Windows.
- **Nada sale de tu equipo.** Sin cuentas ni telemetría. Solo hay dos conexiones posibles: pedir a Steam las carátulas que falten y mirar en GitHub si hay otra versión. Las dos se pueden apagar.
- **Se actualiza sola, si tú quieres.** Avisa, enseña cuánto lleva descargado y conserva tus clips, perfiles y ajustes.

| | |
| --- | --- |
| ![Clips](docs/capturas/clips.png) | ![Editor](docs/capturas/editor.png) |
| ![Juegos](docs/capturas/juegos.png) | ![Perfiles](docs/capturas/perfiles.png) |
| ![Controles en el clip](docs/capturas/controles.png) | ![Grabando el escritorio](docs/capturas/escritorio.png) |
| ![Ajustes de sonido](docs/capturas/sonido.png) | ![Ajustes de aspecto](docs/capturas/ajustes.png) |

Los juegos de las imágenes no existen: son del modo de demostración (`eklypse --demo`).

## Cuánto consume

Medido en un portátil de 2017 con cuatro núcleos y Windows 10, capturando un juego de verdad a 1080p y 60 con clips de 30 segundos. El porcentaje es sobre todo el procesador.

| | Memoria | Procesador |
| --- | --- | --- |
| Esperando un juego | 6 MB | 0,0 % |
| Capturando el juego, tu voz y otro programa | 6 + 177 MB | de 1 a 2 % |
| Ventana abierta y quieta | 51 MB más | menos de 0,1 % |

Son cifras de un solo equipo. De los 177 MB, 55 son los 30 segundos de vídeo en calidad media, y casi todo lo demás lo pide el controlador de la gráfica. Dibujar los controles apenas las cambia. Guardar cada clip con y sin ellos sí: son dos vídeos a la vez, así que esos 55 MB pasan a 110 y el procesador trabaja alrededor de la mitad más. El ejecutable pesa 10 MB y no necesita instalar nada más.

## Cómo lo consigue

- **La tarjeta gráfica hace el trabajo.** Captura, conversión de color y compresión ocurren en la GPU, con el codificador de vídeo que ya trae.
- **Cada cosa vive lo justo.** El proceso residente no carga nada gráfico. El que graba nace con el juego y muere con él, y la ventana solo existe mientras la miras.
- **Espera en vez de preguntar.** Windows avisa cuando cambia la ventana activa; no hay un bucle mirando procesos.
- **Guardar es copiar.** Los segundos ya están comprimidos en memoria, así que un clip se escribe al instante.
- **No toca los juegos.** No inyecta código ni lee su memoria.

Los detalles están en [docs/ARQUITECTURA.md](docs/ARQUITECTURA.md).

## Instalar

Descarga el instalador, `Eklypse-…-Setup.exe`, de [Releases](https://github.com/Xarvx/Eklypse/releases) y ábrelo. No pide permisos de administrador. Crea accesos directos en el escritorio y en el menú Inicio, y se quita desde las aplicaciones de Windows sin tocar tus clips.

Si no quieres instalar nada, en el mismo sitio hay un zip: descomprímelo donde quieras y abre `eklypse.exe`.

Todavía no va firmado, así que Windows puede avisar la primera vez. Junto a cada archivo está su huella SHA-256, para comprobar que es el original, y si lo prefieres puedes compilarlo tú.

### Si vienes de la 0.2.0

Cierra Eklypse y abre el instalador. Encuentra tus perfiles, ajustes y clips, y antes de cambiar nada guarda una copia en `%APPDATA%\Eklypse\backups`. Si guardabas los clips en una carpeta que ya no está en tu perfil, añádela en Ajustes, en Guardado.

### Compilar

Hacen falta [Rust](https://rustup.rs) y las herramientas de C++ de Visual Studio.

```powershell
git clone https://github.com/Xarvx/Eklypse
cd Eklypse
cargo build --profile dist
.\target\dist\eklypse.exe
```

## Límites conocidos

- Con el juego en segundo plano se graba su última imagen, no lo que pase en él. En Windows 10 la captura es de la pantalla, y si no el clip enseñaría tus otras ventanas. Si es lo que buscas, elige todo el escritorio.
- Sin una grabación larga en marcha, esa imagen quieta ocupa como mucho la mitad del clip. Así, al volver, siguen ahí tus últimas jugadas.
- El volumen de cada pista solo se puede cambiar en los clips grabados con «Cada cosa en su pista», que viene apagado. En los demás se cambia el de todo el clip.
- Del escritorio se graba la pantalla principal. Las demás no salen.
- Los controles se encienden también con lo que escribas dentro del juego, como en el chat. No salen los de un juego abierto como administrador, porque Windows no se los cuenta a los demás programas.
- El mando tiene que ser compatible con el de Xbox. Uno de PlayStation solo sale si un programa como DS4Windows lo hace pasar por uno.
- Elegir programas sueltos necesita la versión 2004 de Windows 10 o una posterior. En las anteriores se graba todo lo que suene.
- Windows no deja escuchar por separado las llamadas, así que Eklypse las saca de lo que suena por tus altavoces. Tarda alrededor de un segundo en darse cuenta de que ha empezado una. Si hay dos a la vez por los mismos altavoces, se oyen las dos; y si esos altavoces no van a 48 kHz, todo lo que salga por ellos.
- Si un juego trae su propio chat de voz, puede no oírse en el clip por la misma razón.
- Con auriculares Bluetooth, Windows baja la calidad de lo que oyes mientras se usa su micrófono. Puedes elegir otro o apagar tu voz.
- Hace falta un codificador de vídeo por hardware. Lo tienen casi todas las gráficas de la última década.
- Para ver clips HEVC dentro de Eklypse, Windows necesita su extensión de vídeo HEVC.
- Linux está previsto, pero aún no captura.

## Créditos y licencia

Creado por **iXarvox, con ayuda de Claude**. Las bibliotecas y recursos utilizados están en [CREDITS.md](CREDITS.md).

Licencia [MIT](LICENSE).
