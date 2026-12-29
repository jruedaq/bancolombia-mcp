<p align="center">
  <img src="assets/banner.svg" alt="bancolombia-mcp: tus cuentas y movimientos en tu asistente de inteligencia artificial y en tu terminal. Proyecto no oficial y open source." width="100%">
</p>

<p align="center">
  <a href="https://github.com/jruedaq/bancolombia-mcp/actions/workflows/ci.yml"><img src="https://github.com/jruedaq/bancolombia-mcp/actions/workflows/ci.yml/badge.svg" alt="Estado de las pruebas"></a>
  <a href="#estado-del-proyecto"><img src="https://img.shields.io/badge/estado-alfa-fdda24" alt="Estado: alfa"></a>
  <a href="https://modelcontextprotocol.io"><img src="https://img.shields.io/badge/MCP-servidor_local-2c2a29?logo=modelcontextprotocol&logoColor=white" alt="Servidor MCP local"></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/Rust-1.88+-2c2a29?logo=rust&logoColor=white" alt="Rust 1.88 o posterior"></a>
  <a href="#licencia"><img src="https://img.shields.io/badge/licencia-MIT_o_Apache--2.0-2c2a29" alt="Licencia MIT o Apache 2.0"></a>
</p>

Consulta tus cuentas, tarjetas de crédito y fondos de Bancolombia desde Claude u otro asistente compatible con [MCP](https://modelcontextprotocol.io), o directamente en la terminal con el comando `bcol`.

- **Open source.** Puedes usarlo, revisar el código, modificarlo y aportar, con licencia [MIT](LICENSE-MIT) o [Apache 2.0](LICENSE-APACHE).
- **Entras con tu huella.** En macOS, `bcol` te pide el usuario y la clave una sola vez, los guarda en el llavero del sistema y llena por ti la página del banco, en tu navegador de siempre.
- **Sin intermediarios.** Las consultas salen de tu propio navegador: no hay servidores propios ni telemetría. Si lo usas con un asistente, su proveedor sí recibe lo que consultes.

> [!IMPORTANT]
> Este es un proyecto personal y **no oficial**: no está afiliado a Bancolombia ni cuenta con su aprobación. Usa la API interna de su página web, que puede cambiar o bloquearse sin aviso. Revisa los términos del banco antes de usarlo; lo usas bajo tu responsabilidad.

```console
$ bcol balance
┌───────────────────┬───────────────┬─────────────┐
│ Account           ┆     Available ┆        Owed │
╞═══════════════════╪═══════════════╪═════════════╡
│ Savings *1234     ┆ $4.825.350,75 ┆             │
│ Credit card *4321 ┆ $7.650.000,00 ┆ $350.000,00 │
│ Investment *9876  ┆ $1.500.000,50 ┆             │
└───────────────────┴───────────────┴─────────────┘

$ bcol transactions 1234 --from 2026-12-01 --to 2026-12-28
Savings *1234, 2026-12-01 to 2026-12-28
┌────────────┬─────────────────────────┬───────────────┐
│ Date       ┆ Description             ┆        Amount │
╞════════════╪═════════════════════════╪═══════════════╡
│ 2026-12-27 ┆ COMPRA EN SUPERMERCADO  ┆  -$186.450,00 │
│ 2026-12-26 ┆ TRANSFERENCIA RECIBIDA  ┆   $350.000,00 │
│ 2026-12-24 ┆ PAGO SERVICIOS PUBLICOS ┆  -$142.300,00 │
│ 2026-12-22 ┆ RETIRO EN CAJERO        ┆  -$400.000,00 │
│ 2026-12-15 ┆ PAGO DE NOMINA          ┆ $3.850.000,00 │
│ 2026-12-15 ┆ ABONO INTERESES AHORROS ┆       $812,36 │
└────────────┴─────────────────────────┴───────────────┘
In $4.200.812,36   Out $728.750,00   Net $3.472.062,36
```

<sup>Datos inventados.</sup>

## Contenido

- [Instalación](#instalación)
- [Uso con un asistente](#uso-con-un-asistente)
- [Uso en la terminal](#uso-en-la-terminal)
- [Cómo funciona](#cómo-funciona)
- [Seguridad y privacidad](#seguridad-y-privacidad)
- [Estado del proyecto](#estado-del-proyecto)
- [Problemas frecuentes](#problemas-frecuentes)
- [Desarrollo](#desarrollo)

## Instalación

Necesitas [Rust 1.88 o posterior](https://rustup.rs) y uno de estos navegadores: Google Chrome, Microsoft Edge, Brave o Chromium.

**1. Instala el comando**

```sh
cargo install --git https://github.com/jruedaq/bancolombia-mcp
```

**2. Conecta tu navegador.** Solo se hace una vez:

```sh
bcol extension install
```

El comando prepara una extensión, abre tu navegador, copia al portapapeles la ruta que debes cargar y te muestra los pasos. Si tu navegador está en español, el botón «Load unpacked» dice «Cargar extensión sin empaquetar» o «Cargar descomprimida».

Si no la quieres en el primer navegador que encuentre, elige otro con `--browser edge`, `chrome`, `brave` o `chromium`.

**3. Inicia sesión**

```sh
bcol login
```

La primera vez, `bcol` te pide el usuario y la clave del banco, y los guarda en el llavero de macOS. Luego abre la página del banco en tu navegador, te pide aprobar con Touch ID o con la contraseña de tu Mac, y entra por ti. Si el banco pide otra verificación, la haces tú en su página. Deja abierta esa pestaña mientras usas `bcol`.

Si prefieres no guardar la clave, presiona Enter cuando te pida el usuario y entra a mano en la página. En Linux y Windows siempre es así, por ahora. Antes de decidir, revisa [cómo se protege y qué riesgos quedan](#seguridad-y-privacidad).

> [!NOTE]
> El banco cierra la sesión a los pocos minutos, incluso mientras usas `bcol`. Si guardaste la clave, tu siguiente consulta en la terminal te pide la huella y vuelve a entrar. Si no, ejecuta `bcol login` de nuevo.

**Para actualizar,** repite el paso 1. Si la extensión también cambió, `bcol login` te pedirá que la recargues: usa el botón ↻ de su tarjeta, que en Edge se llama «Volver a cargar».

## Uso con un asistente

`bcol mcp` es un servidor MCP local. No se ejecuta a mano: lo inicia tu asistente.

**Claude Code**

```sh
claude mcp add --scope user bancolombia -- bcol mcp
```

**Claude Desktop** y otros clientes que usan el mismo formato de configuración:

```json
{
  "mcpServers": {
    "bancolombia": {
      "command": "bcol",
      "args": ["mcp"]
    }
  }
}
```

Inicia sesión con `bcol login` y pregunta, por ejemplo:

- «¿Cuánto tengo disponible y cuánto debo en mis tarjetas?»
- «¿En qué se me fue la plata este mes?»
- «Compara mis gastos de octubre y noviembre».

| Herramienta | Qué hace |
|---|---|
| `get_accounts` | Lista tus cuentas, tarjetas y fondos con sus saldos y deudas |
| `get_transactions` | Lista los movimientos de una cuenta de ahorros o corriente entre dos fechas, con totales |
| `session_status` | Indica si tu navegador está conectado, sin consultar al banco |

## Uso en la terminal

| Comando | Qué hace |
|---|---|
| `bcol login` | Inicia sesión con tu navegador. La primera vez te pide el usuario y la clave |
| `bcol balance` | Muestra los saldos y deudas sin revelar los números de cuenta |
| `bcol accounts` | Lista las cuentas, tarjetas y fondos con su número, saldo y deuda |
| `bcol transactions <cuenta>` | Lista los movimientos de los últimos 30 días de una cuenta de ahorros o corriente |
| `bcol status` | Muestra si tu navegador está conectado |
| `bcol logout` | Desconecta tu navegador |
| `bcol logout --forget-password` | También borra el usuario y la clave del llavero |
| `bcol extension remove` | Borra la extensión de este equipo |

Para indicar la cuenta bastan sus últimos 4 dígitos. Las fechas van como `2026-01-31`:

```sh
bcol transactions 1234 --from 2026-01-01 --to 2026-01-31
```

El banco solo entrega los movimientos de los últimos 4 meses, aproximadamente.

`balance`, `accounts` y `transactions` también entregan JSON y CSV:

```sh
bcol transactions 1234 --format csv > movimientos.csv
bcol balance --format json | jq 'map(.owed) | add'   # cuánto debes en tus tarjetas
```

En los movimientos, un valor positivo es plata que entró, y uno negativo, plata que salió. En una tarjeta de crédito, `Available` es el cupo disponible y `Owed` es la deuda a la fecha.

| Código de salida | Significado |
|---|---|
| `0` | Todo bien |
| `1` | Falló la consulta |
| `2` | El comando está mal escrito |
| `3` | No hay sesión o ya terminó |

Un script siempre recibe el código `3` si no hay sesión: las consultas solo entran por ti cuando las ejecutas en una terminal.

## Cómo funciona

```mermaid
sequenceDiagram
    actor P as Tú
    participant C as bcol
    participant E as Extensión
    participant B as Página del banco
    P->>C: bcol login
    C->>B: Abre la página en tu navegador
    P->>C: Apruebas con tu huella
    C->>E: Le entrega el usuario y la clave
    E->>B: Llena el formulario de ingreso
    B-->>E: La página carga tus productos
    E->>C: Se conecta, dentro de tu equipo
    C->>E: Pide saldos o movimientos
    E->>B: Los consulta desde la pestaña
    B-->>E: Responde
    E-->>C: Entrega la respuesta
```

En las pruebas, el banco rechazó las consultas hechas por fuera de su página, así que `bcol` no lo contacta directamente. Cuando ya entraste, la extensión observa las peticiones con las que la página carga tus productos y hace las de `bcol` de la misma forma, desde esa pestaña. Para el banco, son una consulta más de su página.

La extensión solo sabe pedir las listas de tus cuentas, tarjetas y fondos, y los movimientos de una cuenta. No atiende a `bcol` si no hay un ingreso que tú iniciaste. Llena el formulario como lo haría un gestor de contraseñas; si no guardaste la clave, lo llenas tú.

## Seguridad y privacidad

- **La sesión del banco no sale de tu navegador.** La extensión la tiene solo en memoria, y la olvida cuando cierras la pestaña, ejecutas `bcol logout` o pasan diez minutos sin uso.
- **Mientras esté abierta, los programas de tu usuario pueden consultar tus cuentas.** `bcol` los atiende en un puerto local que exige una clave aleatoria, guardada en `~/.local/state/bcol/session.json` (en Windows, `%LOCALAPPDATA%\bcol`). En macOS y Linux solo tu usuario puede leer ese archivo. No uses `bcol` en equipos compartidos.
- **El asistente ve lo que consulta.** Con el servidor MCP, los saldos y movimientos llegan al proveedor de tu asistente, por ejemplo Anthropic si usas Claude. Las descripciones pueden traer nombres de otras personas. De los números largos, como cuentas, teléfonos o documentos, solo se envían los últimos dígitos.
- **La extensión pide lo mínimo:** ver las peticiones de la banca en línea, hacer las suyas desde esa pestaña y comunicarse con `bcol`. No contacta otros servidores ni recoge lo que escribes, y lo único que modifica es el formulario de ingreso, si guardaste tu clave.

**Tu clave del banco,** si la guardas:

- Queda en el llavero de macOS, nunca en un archivo, y no se le entrega al asistente.
- Solo se usa en un ingreso que tú iniciaste, una vez y después de que lo apruebes con Touch ID o con la contraseña de tu Mac. La extensión la escribe únicamente en la página de ingreso del banco, y solo si el formulario es el que conoce.
- Si un ingreso no termina bien, `bcol` no la vuelve a usar: te la pide de nuevo. Así, una clave vieja no bloquea tu usuario por intentos fallidos.
- **Quedan riesgos.** Un programa malicioso que ya se ejecute con tu usuario podría robarla, y ante el banco tú respondes por el uso de tu clave. Si no te convence, no la guardes: todo lo demás funciona igual.

Para reportar una vulnerabilidad, sigue las indicaciones de [SECURITY.md](SECURITY.md).

## Estado del proyecto

Es una versión **alfa**. Esto es lo que se ha comprobado:

| Qué | Estado |
|---|---|
| Ingreso, consultas y servidor MCP contra un banco simulado | Probado en macOS, con Edge y Chromium |
| Cuenta de ahorros real | Funcionan el ingreso, el saldo y los movimientos, en macOS con Edge |
| Cuenta corriente real | Experimental: falta probarla |
| Tarjetas de crédito reales | Se listan con su cupo disponible y su deuda, en macOS con Edge. Todavía no muestra sus movimientos |
| Fondos de inversión reales | Experimental: el banco todavía rechaza la consulta de su saldo |
| Ingreso con la clave guardada | Funciona con el banco real, en macOS con Edge |
| Linux y Windows | Solo pruebas automáticas, sin navegador |

Compara siempre los resultados con la página o la app del banco. Si algo no coincide, [cuéntalo en un issue](https://github.com/jruedaq/bancolombia-mcp/issues).

## Problemas frecuentes

| Qué ves | Qué hacer |
|---|---|
| `no session arrived` | Revisa que la extensión esté activa y que alcances a ver tus productos en la página del banco |
| `the extension in your browser is out of date` | Recárgala en la página de extensiones y repite el comando |
| `the session ended` | El banco la cerró o cerraste su pestaña. Ejecuta `bcol login` |
| `The last login with your saved password did not finish` | Escribe de nuevo el usuario y la clave, por si cambiaste la clave o quedó mal escrita |
| macOS pide la contraseña del llavero | Puede pasar una vez después de actualizar `bcol`. Escribe la contraseña de tu Mac y elige «Permitir siempre» |
| La extensión muestra un `!` | Deja el cursor sobre el ícono para ver la causa. Si `bcol` no respondió, ejecuta `bcol extension install` |
| `the bank's response is not JSON` | El banco puede estar en mantenimiento o bloqueando la consulta. Espera antes de intentarlo de nuevo |
| `the format of the bank's response changed` | El banco cambió su API: abre un issue con el mensaje |
| Tu asistente no encuentra `bcol` | En su configuración, reemplaza `bcol` por la ruta completa que muestra `which bcol` |

Al reportar un problema, **no incluyas números de cuenta, saldos ni capturas de tus movimientos**. Este diagnóstico describe las respuestas del banco sin mostrar datos personales:

```sh
git clone https://github.com/jruedaq/bancolombia-mcp && cd bancolombia-mcp
cargo run --example probe
```

## Desarrollo

```sh
cargo test                             # pruebas de Rust
node --test tests/extension.test.mjs   # pruebas de la extensión
cargo clippy --all-targets -- -D warnings
cargo fmt
```

Las pruebas usan un banco simulado con datos inventados: nunca contactan a Bancolombia. Los aportes son bienvenidos. Todo el proyecto está en inglés, menos este README.

## Licencia

Puedes usarlo bajo la licencia [MIT](LICENSE-MIT) o la [Apache 2.0](LICENSE-APACHE), la que prefieras.

«Bancolombia» es una marca de su respectivo titular. Aquí solo se usa para indicar con qué banco funciona la herramienta.
