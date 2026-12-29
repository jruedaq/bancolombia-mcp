# Seguridad

## Reportar una vulnerabilidad

Usa el [formulario privado de GitHub](https://github.com/jruedaq/bancolombia-mcp/security/advisories/new). No abras un issue público ni incluyas tokens, cookies o datos reales de tus cuentas.

Solo recibe correcciones la versión más reciente.

Si crees que alguien usó tu sesión o tu clave, comunícate primero con el banco por sus canales oficiales.

## Qué se considera una vulnerabilidad

- Que la sesión, el token o las cookies aparezcan en la salida, en los registros o en un archivo que otros usuarios del equipo puedan leer.
- Que los datos de la sesión se envíen a un sitio distinto del banco.
- Que `bcol` guarde una sesión sin que alguien haya ejecutado `bcol ingresar`.
- Que el servidor MCP revele un número de cuenta completo o permita algo más que consultar.

## Qué queda por fuera

- Un equipo ya comprometido. Un programa que se ejecute con tu usuario puede leer la sesión guardada, igual que podría leer los datos de tu navegador.
- Los cambios o bloqueos de la página y la API del banco.
