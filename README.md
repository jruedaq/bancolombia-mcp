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

Consulta tus cuentas de Bancolombia desde Claude u otro asistente compatible con [MCP](https://modelcontextprotocol.io), o directamente en la terminal con el comando `bcol`.

- **Open source.** Puedes usarlo, revisar el código, modificarlo y aportar, con licencia [MIT](LICENSE-MIT) o [Apache 2.0](LICENSE-APACHE).
- **Tu clave no pasa por aquí.** Inicias sesión en la página del banco, con tu navegador de siempre.
- **Sin intermediarios.** `bcol` consulta al banco desde tu equipo: no hay servidores propios ni telemetría. Si lo usas con un asistente, su proveedor sí recibe lo que consultes.

> [!IMPORTANT]
> Este es un proyecto personal y **no oficial**: no está afiliado a Bancolombia ni cuenta con su aprobación. Usa la API interna de su página web, que puede cambiar o bloquearse sin aviso. Revisa los términos del banco antes de usarlo; lo usas bajo tu responsabilidad.

```console
$ bcol balance
┌────────────────┬───────────────────┐
│ Account        ┆ Available balance │
╞════════════════╪═══════════════════╡
│ Savings *1234  ┆     $4.825.350,75 │
│ Checking *5678 ┆     $1.200.000,00 │
└────────────────┴───────────────────┘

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

El comando prepara una extensión, copia su ruta al portapapeles y te muestra cómo cargarla. Si tu navegador está en español, el botón «Load unpacked» dice «Cargar extensión sin empaquetar» o «Cargar descomprimida».

Si no la quieres en el primer navegador que encuentre, elige otro con `--browser edge`, `chrome`, `brave` o `chromium`.

**3. Inicia sesión**

```sh
bcol login
```

Se abre la página del banco en tu navegador. Entra como siempre y, cuando veas tus productos, vuelve a la terminal: `bcol` ya puede consultarlos.

> [!NOTE]
> El banco cierra la sesión después de unos minutos sin uso. Cuando pase, ejecuta `bcol login` de nuevo.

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

- «¿Cuánto tengo disponible en mis cuentas?»
- «¿En qué se me fue la plata este mes?»
- «Compara mis gastos de octubre y noviembre».

| Herramienta | Qué hace |
|---|---|
| `get_accounts` | Lista las cuentas con su saldo disponible |
| `get_transactions` | Lista los movimientos de una cuenta entre dos fechas, con totales |
| `session_status` | Indica si hay una sesión, sin consultar al banco |

## Uso en la terminal

| Comando | Qué hace |
|---|---|
| `bcol login` | Inicia sesión con tu navegador |
| `bcol balance` | Muestra los saldos sin revelar los números de cuenta |
| `bcol accounts` | Lista los productos con su número completo y saldo |
| `bcol transactions <cuenta>` | Lista los movimientos de los últimos 30 días |
| `bcol status` | Muestra si hay una sesión guardada |
| `bcol logout` | Borra la sesión guardada en este equipo |
| `bcol extension remove` | Borra la extensión de este equipo |

Para indicar la cuenta bastan sus últimos 4 dígitos. Las fechas van como `2026-01-31`:

```sh
bcol transactions 1234 --from 2026-01-01 --to 2026-01-31
```

`balance`, `accounts` y `transactions` también entregan JSON y CSV:

```sh
bcol transactions 1234 --format csv > movimientos.csv
bcol balance --format json | jq 'map(.available) | add'
```

Un valor positivo es plata que entró, y uno negativo, plata que salió.

| Código de salida | Significado |
|---|---|
| `0` | Todo bien |
| `1` | Falló la consulta |
| `2` | El comando está mal escrito |
| `3` | No hay sesión o ya venció |

## Cómo funciona

```mermaid
sequenceDiagram
    actor P as Tú
    participant C as bcol
    participant B as Página del banco
    participant E as Extensión
    P->>C: bcol login
    C->>B: Abre la página en tu navegador
    P->>B: Escribes tu usuario y tu clave
    B-->>E: La página carga tus productos
    E->>C: Entrega la sesión, sin salir de tu equipo
    C->>B: Consulta saldos y movimientos
```

La extensión solo observa las peticiones con las que la página carga tus productos, que ocurren después de que el banco te deja entrar. De ahí toma los datos que identifican la sesión y se los pasa a `bcol`, que los descarta si no ejecutaste `bcol login`.

`bcol` se identifica ante el banco con su propio nombre. No imita un navegador ni intenta evadir bloqueos.

## Seguridad y privacidad

- **La sesión se guarda en tu equipo**, en `~/.local/state/bcol/session.json` (en Windows, `%LOCALAPPDATA%\bcol`). En macOS y Linux solo tu usuario puede leer ese archivo. Se borra con `bcol logout` o cuando el banco la rechaza.
- **Trátala como una clave.** Mientras esté vigente, quien copie ese archivo podría usar tu sesión. No uses `bcol` en equipos compartidos.
- **El asistente ve lo que consulta.** Con el servidor MCP, los saldos y movimientos llegan al proveedor de tu asistente, por ejemplo Anthropic si usas Claude. Las descripciones pueden traer nombres de otras personas. De los números de cuenta solo se envían los últimos dígitos.
- **La extensión pide lo mínimo:** ver las peticiones al dominio de la banca en línea y comunicarse con `bcol`. No lee ni modifica páginas.

Para reportar una vulnerabilidad, sigue las indicaciones de [SECURITY.md](SECURITY.md).

## Estado del proyecto

Es una versión **alfa**. Esto es lo que se ha comprobado:

| Qué | Estado |
|---|---|
| Ingreso, consultas y servidor MCP contra un banco simulado | Probado en macOS, con Edge y Chromium |
| Cuentas reales de Bancolombia | Falta validarlo |
| Cuentas corrientes y tarjetas de crédito | Experimental |
| Linux y Windows | Solo pruebas automáticas, sin navegador |

Compara siempre los resultados con la página o la app del banco. Si algo no coincide, [cuéntalo en un issue](https://github.com/jruedaq/bancolombia-mcp/issues).

## Problemas frecuentes

| Qué ves | Qué hacer |
|---|---|
| `no session arrived` | Revisa que la extensión esté activa y que alcances a ver tus productos en la página del banco |
| La extensión muestra un `!` | Ejecuta `bcol extension install` otra vez. Si dejas el cursor sobre el ícono, verás la causa |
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
