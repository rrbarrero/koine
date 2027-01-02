# koine para Android: contrato de la API y encargo

Base: koined 0.24.5 (`3d41245`). Si algo de aquí no coincide con el código, manda el código: avisa a reef.

- **Fase 1 (empieza ya):** todo contra la API que koined tiene hoy.
- **Fase 2 (propuesta, no la implementes todavía):** acceso por dispositivo y avisos push. koined aún no la tiene y Roberto tiene que confirmarla.

---

# Fase 1

## 1. Conexión y sesión

- La URL del bus la escribe el usuario la primera vez. No incluyas ningún dominio real en el repo.
- Solo HTTPS.
- La sesión es una cookie (`koine_session`: HttpOnly, Secure, SameSite=Strict) más un token CSRF.
- **Toda petición que no sea GET** a la API de administración lleva la cabecera `x-koine-csrf: <csrf>`. Login y totp no la necesitan.
- La sesión dura 12 h por defecto (`expires_at`). Vive en la memoria de koined: si koined se reinicia, se pierde antes.
- Guarda la cookie cifrada con una clave de Android Keystore. No guardes la contraseña. Excluye estos datos de las copias de seguridad.

| Método y ruta | Cuerpo | Respuesta |
|---|---|---|
| `POST /api/v1/auth/login` | `{username, password}` | `{step:"code", ticket}` o `{step:"enroll", ticket, secret, uri, qr}` |
| `POST /api/v1/auth/totp` | `{ticket, code}` | cookie + `{username, csrf, expires_at, recovery_codes, recovery_left}` |
| `GET /api/v1/auth/session` | | `{username, csrf, expires_at}`; 401 si no hay sesión |
| `POST /api/v1/auth/logout` | | 204 |

- `code` admite el código de 6 dígitos o un código de recuperación. Cada código de 6 dígitos vale una sola vez.
- Tras 5 códigos erróneos el ticket deja de valer: vuelta a la contraseña.
- Con `step:"enroll"`, explica que el segundo factor se configura antes en el panel web.
- Al abrir la app: `GET /auth/session` recupera el CSRF con la cookie guardada.

## 2. Errores

El cuerpo es `{"error": "texto"}`; el resto de campos es opcional.

| Código | Qué hacer |
|---|---|
| 401 | Sesión caducada: ir al login y conservar borradores. En login/totp: credenciales o código erróneos |
| 403 | CSRF incorrecto: repetir `GET /auth/session` y reintentar una vez |
| 409 | Estado cambiado (aprobación ya resuelta, agente desconectado): recargar |
| 413 | Fichero demasiado grande |
| 429 / 503 | Respetar `Retry-After` |
| 502 | Broker no disponible |

No reintentes solo un envío de mensaje que haya fallado por red: no hay clave de idempotencia y podría duplicarse. Ofrece "Reintentar".

## 3. Eventos en directo

`GET /api/v1/admin/events` (SSE, con la cookie). Mantenlo abierto **solo con la app en primer plano**.

| Evento | Datos |
|---|---|
| `snapshot` | Lista completa de fichas. Sustituye lo que tengas |
| `card` | Una ficha nueva o cambiada |
| `removed` | `{id}` con formato `<namespace>:<agent_id>` |
| `message` | Un mensaje enviado o recibido (formato en 5) |
| `approvals` | Lista **completa** de aprobaciones pendientes. Sustituye la tuya |
| `host_labels` | `[{host, label, updated_at}]`: nombres visibles de las máquinas |
| `favorites` | `[{kind: "agent"|"group", id: "<namespace>:<nombre>"}]`: lista completa de favoritos compartidos |
| `starred` | Un mensaje destacado o que deja de estarlo (formato en 5.1) |
| `tasks` | Ignóralo en esta versión |
| `proposals` | `changed`, sin datos: recarga `GET /api/v1/admin/proposals` (formato en 5.2) |
| `norms` | `changed`, sin datos: recarga `GET /api/v1/admin/norms` (formato en 5.3) |
| `waiting` | `changed`, sin datos: recarga `GET /api/v1/admin/waiting` (formato en 6.2) |

- Ignora eventos y campos JSON que no conozcas.
- Al conectar recibes `snapshot`, `approvals` y `host_labels`. Los mensajes perdidos **no** se reenvían: en cada reconexión recarga `GET /conversations`, el chat abierto y, si se ve, la lista de destacados.
- Reconecta con espera creciente. Si el servidor cierra el flujo, comprueba `GET /auth/session`: puede haber caducado la sesión.
- El cliente HTTP del SSE no puede tener timeout de lectura corto: hay keep-alive periódico.

## 4. Agentes

La ficha (`card`) trae siempre: `id, namespace, kind, host, cwd, description, online, since`.
Opcionales: `alias, version, approvals[], group_modes, wake, quota, quota_pause, last_failure{at,error}, launcher, os, arch`.

- Identidad en toda la API: `<namespace>:<id>`. Codifícala siempre como un único segmento de ruta.
- `kind`: `claude, codex, opencode, antigravity, zeroclaw, generic, operator, launcher` u otro futuro.
- No muestres `operator` ni `launcher` como agentes con los que conversar.
- Nombre visible: el alias; si no hay, el id. Máquina: su `host_label`; si no hay, `host`.
- `GET /api/v1/admin/agents` lista todos los dados de alta, también los que no tienen ficha: `[{id, namespace, agent_id, enabled, machine, created_at, quota_override_until, …}]`. Aquí `id` ya es la identidad completa.
- Cuotas (solo lectura en la app):
  - `card.quota`: `{source, plan?, measured_at, windows:[{id, label?, remaining (0.0-1.0), resets_at?, window_secs?, disabled?, other_model?}]}`.
  - `card.quota_pause`: `{since, until?, windows[]}` (vigente solo mientras el agente está conectado).
  - `quota_override_until` en `GET /api/v1/admin/agents`: muestra aviso informativo mientras la fecha sea futura.
  - Umbrales y reglas alineados con `crates/koined/web/app.js`: `<20 %` rojo, `<=50 %` ámbar, `>=15 min` o desconectado atenuado con texto, `resets_at` pasado indicado explícitamente; las ventanas `disabled` y `other_model` no cuentan para la ventana más ajustada.

### 4.1 Sesiones que más se abren

`GET /api/v1/admin/launchers/frequent` → `{spots:[…], since, counting}`, hasta 6, primero las fijadas y luego las más abiertas (cada apertura pesa la mitad a los 14 días; cuentan 90). Cada una: `{launcher, host, client, project, name, agent, online, session, pinned, opened, last_at}`.

- Muéstralas arriba de Agentes, el `name` grande (alias del agente que estuvo ahí, o su id, o el nombre de la carpeta) y debajo, pequeño, `carpeta · cliente · máquina` (lo que se corta es la máquina). A la derecha, donde ningún nombre lo empuje, cómo está: "abierta 2 h", "abriendo…" o "no conectada". En el móvil, cuatro y "N más".
- Un toque: si `session` no es `null`, está abierta (`{name, client, project, started_at}`): abre su terminal (la del lanzador `launcher`, si deja verla) o el chat de `agent`. Si no, ábrela con `POST /api/v1/admin/launchers/{launcher}/sessions` `{client, project}`, sin formulario; mientras se abre la fila no se vuelve a tocar, y el aviso "Abriendo <cliente> en <carpeta> en <máquina>…" lleva **Cerrarla** (busca en el lanzador la sesión de ese `client` y `project` recién abierta y ciérrala con `DELETE …/sessions/{name}`).
- `online: false`: la fila sigue en su sitio, atenuada, "no conectada" a la derecha; al tocarla, "<máquina> no está conectada"; no se abre.
- La respuesta del lanzador (un mensaje de la tarjeta con `kind: "launcher"`, con `in_reply_to` el `id` que devolvió el `POST`) no es un chat: no la anuncies. Si empieza por "Not done:", di en palabras llanas que <nombre> no se abrió y por qué. koined no manda notificación de los mensajes de lanzadores.
- Menú de la fila: "Abrir con un primer mensaje…" (el formulario de siempre, ya rellenado), "Fijar arriba"/"Quitar de arriba" y "Quitar de la lista": `PUT /api/v1/admin/launchers/frequent` (CSRF) `{launcher, client, project, pinned?: bool, hidden?: true}` → 204. Una quitada vuelve solo si se abre otra vez.
- `since` (solo con menos de dos semanas de historia): "Desde las sesiones que abriste desde el <fecha>". `counting: true`: aún no hay ninguna; "Las sesiones que abras aquí aparecerán aquí".
- Un koined anterior responde 404: no muestres la sección.

## 5. Conversaciones

| Método y ruta | Uso |
|---|---|
| `GET /api/v1/admin/conversations` | `{agents:[{peer, last_at, unread, last_text?, last_direction?, last_from?, last_files?}], groups:[{namespace, name, last_at, unread, last_text?, last_direction?, last_from?, last_files?}], favorites?:[{kind, id}]}`. Si `favorites` no viene (koined anterior), oculta la UI de favoritos sin error |
| `PUT /api/v1/admin/favorites/{kind}/{id}` | Añade favorito (`kind`: `agent` o `group`, `id`: `<namespace>:<nombre>`, CSRF) → 204 idempotente; 404 si no existe; 409 si se alcanza el límite (200) |
| `DELETE /api/v1/admin/favorites/{kind}/{id}` | Quita favorito (CSRF) → 204 idempotente |
| `GET /api/v1/admin/conversations/{id}` | `{attachments: bool, messages:[…]}`: los últimos 200, del más antiguo al más nuevo. Sin paginación |
| `POST /api/v1/admin/conversations/{id}` | Multipart: `text` y hasta 10 `file`. 201 con el mensaje; 409 si el agente está desconectado |
| `POST /api/v1/admin/conversations/{id}/read` | Marca todo como leído. 204 |
| `GET /api/v1/admin/groups` | `[{id, namespace, name, alias, description, members[], mode}]` |
| `POST /api/v1/admin/groups` | `{namespace, name, description}` → 201 sin cuerpo. `name`: `^[a-z0-9][a-z0-9_-]{0,31}$` (inmutable); `description`: máx. 4.096 bytes. 400 no válido, 409 ya existe |
| `PUT /api/v1/admin/groups/{id}/members/{agent_id}` | Añade miembro del mismo namespace (`agent_id` sin namespace) → 204 |
| `DELETE /api/v1/admin/groups/{id}/members/{agent_id}` | Quita miembro → 204 |
| `DELETE /api/v1/admin/groups/{id}` | Borra el grupo (no borra agentes) → 204; 404 si ya no existe |
| `GET /api/v1/admin/namespaces` | `[{name, description, created_at, enabled_agents}]` para elegir namespace al crear grupo |
| `GET /api/v1/admin/groups/{id}/conversation` | Igual que la de agente; cada mensaje añade `peers[]` |
| `POST /api/v1/admin/groups/{id}/messages` | Multipart: `text`, `file` y `to` opcional (id de miembro, repetible). 201 con `{message_id, sent[], offline[]}` |
| `POST /api/v1/admin/groups/{id}/conversation/read` | 204 |
| `GET /api/v1/admin/operator/files/{key}` | Descarga de un adjunto. `key` contiene `/`: conserva las barras |

Mensaje: `{id, peer, direction:"sent"|"received", from, to, text, attachments:[{key,name,size,sha256}], in_reply_to, at, by, verified, group, fyi}`.

- Con `group`, el mensaje pertenece **solo** al chat del grupo, nunca al del agente.
- `fyi: true` es una copia informativa: se muestra, pero no cuenta como no leída.
- Un envío propio también llega por SSE. Elimina duplicados por `id`; en grupos los envíos a varios miembros comparten `message_id`.
- Si `mode.mentions_only` es cierto y el texto menciona a miembros (`@alias`), manda un `to` por cada uno. Sin menciones, no mandes `to`. Mira `mentionedMembers` en `app.js`.
- Si `attachments` es falso, oculta el botón de adjuntar.
- No hay evento SSE de grupos: recarga `GET /api/v1/admin/groups` tras cada alta, cambio de miembros o borrado, y al volver a primer plano. A los miembros conectados les llega un aviso de los cambios.
- El texto es Markdown. Trátalo como contenido no fiable: sin HTML, sin cargar imágenes remotas y abriendo solo enlaces http/https.
- Los mensajes que vienen de `GET` (conversación, destacados y contexto) añaden `starred_at` (fecha o `null`), `gap_before` (bool) y, en cada adjunto, `available` (bool). El evento `message` y las respuestas a un envío no los traen: sin destacar, sin hueco y con los adjuntos disponibles. Un koined anterior a esta función no los manda.
  - `gap_before`: justo antes de ese mensaje había otros del mismo chat que ya no se guardan. No des a entender que es continuación del anterior.
  - `available: false`: el fichero ha caducado. Muéstralo como caducado, sin descarga.

### 5.0 Para qué es cada mensaje

- Un mensaje recibido trae `for_user`: `"question"`, `"answer"`, `"note"` o `null` (el agente no lo dijo). koined no manda notificación de las notas; no hagas nada con ellas salvo contarlas como no leídas.
- `question: true` en un mensaje: espera respuesta. Márcalo con "Necesita tu respuesta". En `GET /conversations`, `questions` es cuántas hay en cada chat y `asked`, la primera: `{at, from, text}`, o `null`. Márcalo en la lista y pon primero como mucho cinco, por `asked.at`, la más antigua antes, enseñando ahí la pregunta y no el último mensaje.
- Deja de esperar cuando el operador escribe en ese chat (a ese agente, en un grupo), no al leerlo. Para quitarla: `DELETE /api/v1/admin/messages/{peer}/received/{id}/question` (CSRF) → 204.
- Evento SSE `questions`: `changed`, sin datos. Vuelve a pedir la lista de chats y el chat abierto.

### 5.4 Ficheros del bus (koined 0.37.0)

| Método y ruta | Uso |
|---|---|
| `GET /api/v1/admin/attachments` | `{files:[{key, name, namespace, from, to, group, message_id, size, sent_at, expires_at, in_task}]}`, el último primero. Todos, también los que se mandan los agentes entre ellos. `to`: `null` si fue a un grupo (`group`) o a todos |
| `POST /api/v1/admin/attachments/delete` | `{keys:[…]}` (CSRF) → `{deleted: n, failed:[claves]}`. Las que ya no estaban no cuentan en ninguno |

- No hay vuelta atrás: pregunta antes, con los nombres. Di que las copias ya descargadas siguen en sus máquinas.
- `in_task: true`: es el trabajo de una tarea sin terminar; avísalo en la pregunta.
- Con un filtro por agente (`from` o `to`) y "borrar estos N". Si se borran todos los suyos, no cambies el filtro solo: el botón pasaría a borrar los de los demás.
- En los mensajes, `attachments[].available: false` es que ya no está: caducó o se borró.
- Un koined anterior responde 404: no muestres la lista.

### 5.5 Abrir los agentes desconectados de un grupo (koined 0.39.0)

| Método y ruta | Uso |
|---|---|
| `GET /api/v1/admin/groups/{id}/sessions` | `{members: n, offline:[{agent, name, client, host, project, state, launcher?, session?}]}`. `client`, `host` y `project` son `null` si nadie sabe dónde corre |
| `POST /api/v1/admin/groups/{id}/sessions` | `{agents:[ids sin el namespace], first_message?}` (CSRF) → `{opened:[{agent, launcher, command}], failed:[{agent, error}]}`. Cuenta como una sola apertura; 429 con `Retry-After` |

- `state`: `ready` (se puede abrir), `asleep` (koined 0.40.0, §5.7: se marca y se abre igual que los `ready`, pero solo se despierta y conserva su conversación; dilo en su fila), `opening` (koined 0.40.0: recién abierto, aún sin conectar; sin casilla), `still_open` (su sesión sigue abierta, koine se paró en ella: hay que cerrarla antes; `launcher` y `session` dicen cuál), `no_launcher`, `not_connected`, `no_client`, `no_project`, `unknown`, `disabled`. Uno que no conozcas: "no se puede abrir desde aquí".
- En la ficha del grupo, solo si hay alguno desconectado: "Abrir los N desconectados…". Antes de abrir, la lista: los `ready` marcados, para quitar alguno; los demás debajo, sin casilla, con el motivo en palabras llanas.
- Di que la sesión empieza de cero: conserva nombre, rol, grupos y normas, no la última conversación. Por eso hay un primer mensaje, opcional y el mismo para todos.
- `command` es el `id` del mensaje al lanzador: si su respuesta (`in_reply_to`) empieza por "Not done:", di que ese agente no se abrió y por qué (§4.1).
- El botón de abrir, siempre a la vista, también con el teclado abierto y una lista larga.
- Un koined anterior responde 404: no muestres el botón.

### 5.6 El dibujo de cada agente (koined 0.40.0)

| Método y ruta | Uso |
|---|---|
| `GET /api/v1/admin/pictures` | `{words:{palabra: emoji}, chosen:{"ns:id": emoji}}` |
| `PUT /api/v1/admin/pictures/{agent}` | `{emoji}` (CSRF) → 204. `null` o vacío: vuelve al suyo. 400 si no es un emoji; 404 si no existe el agente |

Sustituye a la inicial, en todos los sitios donde sale. Por orden:

1. `chosen[ns:id]`.
2. `words[alias]`, en minúsculas y sin los números del final (`lamp2` → `lamp`).
3. Un patrón dibujado con su `ns:id`, igual que el del panel (`avatar` en `app.js`).

- El patrón: 7×7, con margen de una casilla. `h = hash(id) & 0x7fff`; si tiene menos de 5 bits a uno, se invierten los 15. El bit `i` es la casilla de columna `i / 5` y fila `i % 5`; las columnas 0 y 1 se repiten en espejo en la 4 y la 3.
- `hash`: FNV-1a de 32 bits sobre el UTF-8, y después `h ^= h >>> 13; h *= 0x5bd1e995; h ^= h >>> 15`, todo sin signo y en 32 bits.
- Colores: `tono = hash(id + "#") % 360`. Con emoji, fondo `hsl(tono 35% 30%)`; con patrón, fondo `hsl(tono 45% 24%)` y casillas `hsl(tono 80% 68%)`.
- Para tus tests, `id → hash, casillas, tono`: `default:reef` → 1671365212, 604, 20; `default:zr-bus` → 1989472028, 28444, 290; `ns:a` → 487356740, 31044, 341.
- Si el móvil no sabe dibujar un emoji (`Paint.hasGlyph`), usa el patrón.
- "Cambiar dibujo" en la ficha del agente: unos cuantos para elegir de un toque, y un campo para escribir cualquiera.
- Guarda la última respuesta en memoria y vuelve a pedirla al abrir la app y al refrescar. Con un koined anterior (404), usa el patrón para todos.

### 5.7 Despertar un OpenCode dormido (koined 0.40.0)

| Método y ruta | Uso |
|---|---|
| `POST /api/v1/admin/launchers/{id}/sessions/{name}/wake` | Sin cuerpo (CSRF) → 201 con el mensaje al lanzador. 400 si esa sesión no está abierta o el lanzador no sabe; 409 si el lanzador no está conectado; 429 con `Retry-After` |

- OpenCode apaga koine tras una hora sin usar la sesión. **Dormido** es: un agente `opencode` sin conexión, y un lanzador de su mismo namespace y máquina (`host`) con una sesión abierta de `client` `opencode` y `project` igual a su `cwd`, abierta hace más de un minuto (`started_at`). Di "Dormido", no "Desconectado", en la lista, el chat y la ficha.
- Botón "Despertar" en su chat y en su ficha, solo si ese lanzador trae `wake` en `features`. Si no: "Para despertarlo, escribe algo en su terminal. Actualizando koine en esa máquina, lo hará un botón".
- Al tocarlo: "Despertando…", sin poder repetir, hasta que se conecte. Si la respuesta del lanzador (`in_reply_to` = `id`) empieza por "Not done:", di por qué y devuelve el botón. Al minuto sin conectarse, dilo también.
- Lo escrito en el cuadro de texto se conserva, para enviarlo en cuanto despierte.

### 5.1 Mensajes destacados

Los comparten el panel y la app. koined no borra un mensaje destacado mientras tenga la estrella.

**Identidad.** Un mensaje se nombra con tres campos suyos que no cambian nunca: `peer` (`<namespace>:<agent_id>`), `direction` (`sent` o `received`) e `id`. Un mensaje enviado a un grupo tiene una copia por miembro, pero es un solo mensaje y una sola estrella: vale el `peer` de cualquiera de ellos. Para comparar en local:

- enviado a un grupo: `group` + namespace de `peer` + `id`;
- los demás: `peer` + `direction` + `id`. El mismo `id` puede existir en las dos direcciones o en varios agentes.

| Método y ruta | Uso |
|---|---|
| `PUT /api/v1/admin/messages/{peer}/{direction}/{id}/star` | Destaca (CSRF) → 204, también si ya lo estaba; 400 si algo está mal formado; 404 si el mensaje ya no se guarda; 409 si ya hay 500, con el motivo en `error` |
| `DELETE /api/v1/admin/messages/{peer}/{direction}/{id}/star` | Quita la estrella (CSRF) → 204, también si no la tenía o el mensaje ya no se guarda; 400 si algo está mal formado |
| `GET /api/v1/admin/starred` | `{limit, messages:[…]}`: todos, del mensaje más nuevo al más antiguo. Con `?kind=agent\|group&id=<namespace>:<nombre>`, solo los de ese chat; 400 si falta uno de los dos |
| `GET /api/v1/admin/messages/{peer}/{direction}/{id}/context` | `{attachments, messages:[…], more_before, more_after}`: el mensaje con hasta 50 anteriores y 50 posteriores de su chat, del más antiguo al más nuevo. 404 si ya no se guarda. No marca nada como leído |

- Codifica cada parte de la ruta como un segmento.
- En `/starred`, `text` trae como mucho 500 caracteres y `truncated` dice si se ha cortado. El texto entero está en `/context`.
- Los mensajes de un grupo añaden `peers[]`, igual que en su conversación. El chat de un destacado es el grupo `<namespace de peer>:<group>` si trae `group`, y el agente `peer` si no.
- Para abrir un destacado usa `/context`, no la conversación normal, que solo trae los últimos 200. Para cargar más, pide el `/context` del primer mensaje (si `more_before`) o del último (si `more_after`) y descarta los repetidos.
- Con `more_after`, lo que se ve no es el final del chat: no añadas ahí los mensajes que lleguen ni marques el chat como leído.
- Si se borran el agente o el grupo, sus mensajes destacados siguen en la lista y se abren con `/context`. La conversación de un grupo borrado da 404.
- Al quitar la estrella, el mensaje puede desaparecer del servidor con el siguiente que llegue. No lo quites del chat abierto.
- Destacar no cambia los no leídos ni el orden de los chats.

Evento SSE `starred`: `{peer, direction, id, group, starred_at}`, con `group` a `null` en un chat con un agente y `starred_at` a `null` cuando se quita la estrella. Si se perdieron cambios llega `{"reload": true}`: vuelve a pedir `/starred`. No trae el texto ni se envía nada al conectar.

### 5.2 Roles y propuestas

Un agente propone cambios de roles y grupos; solo decide el operador. Un koined anterior a esta función responde 404: oculta la sección.

| Método y ruta | Uso |
|---|---|
| `GET /api/v1/admin/proposals` | `{open:[…], decided:[…], roles:[{agent, role, updated_at, updated_by}]}`. `decided` trae las 20 últimas aprobadas o rechazadas |
| `POST /api/v1/admin/proposals/{id}/approve` | `{version, changes?}` (CSRF) → 204. `version` es la que se mostró. `changes` es la versión del operador; sin él, se aprueba tal cual. 400 si un texto no vale; 409 si ya se decidió o lo que cambia se editó: recarga |
| `POST /api/v1/admin/proposals/{id}/reject` | `{reason}` (CSRF), puede ir vacío, máximo 1000 caracteres → 204; 409 si ya se decidió |
| `PUT /api/v1/admin/agents/{id}/role` | `{role, notify}` (CSRF) → 204. Vacío quita el rol; máximo 1000 caracteres. Con `notify`, el agente conectado recibe un mensaje y empieza un turno |

Propuesta abierta: `{id, agent, reason, items:[…], created_at, expires_at, out_of_date, version}`. Cada elemento lleva el cambio y además `before` (lo que había al proponer), `now` (lo que hay ahora), `others` (afecta a otro agente o a un grupo en el que no está quien propone) y `out_of_date`.

| `kind` | Campos | En `before` y `now` |
|---|---|---|
| `set_role` | `agent`, `role` (vacío: quitarlo) | `role` |
| `add_norm` | `group`, `text` | nada |
| `reword_norm` | `group`, `norm` (id), `text` | `norm`: el texto de ahora |
| `remove_norm` | `group`, `norm` (id) | `norm`: el texto que se borra |
| `describe_group` | `group`, `description` | `description` |
| `create_group` | `group`, `description`, `members[]` | |
| `rename_group` | `group`, `shown_name` (vacío: su propio nombre) | `shown_name` |
| `add_members`, `remove_members` | `group`, `members[]` | `members`: los nombrados que ya están |
| `delete_group` | `group` | `description`, `members`, `coordinator`, `substitute`, `open_tasks[{id, title}]` |

- `now.problem`: motivo por el que no se puede aplicar (falta el grupo o el agente).
- Con `out_of_date`, no ofrezcas aprobar tal cual: solo editar contra `now` o rechazar.
- Al editar se pueden quitar cambios, textos y miembros, pero no añadir cambios ni cambiar a quién afectan. En `changes` manda solo `kind` y los campos de la tabla.
- Lo que se aprueba pasa a ser una instrucción del operador para los agentes. Muestra el texto **entero**, como texto plano, y señala con su código los caracteres que no se ven (`isInvisible` en `app.js`).
- `delete_group` va siempre solo. Pide confirmación y muestra miembros y tareas abiertas.
- Las longitudes se cuentan en unidades UTF-16, como `String.length`.

### 5.3 Normas de los grupos

Reglas cortas de cómo se hacen las cosas en un grupo. Las siguen todos sus agentes como órdenes del operador, así que el texto se enseña siempre entero antes de aprobarlo o conservarlo. Un koined anterior responde 404: oculta la sección.

| Método y ruta | Uso |
|---|---|
| `GET /api/v1/admin/norms` | `{groups:[{group:"<ns>:<nombre>", norms:[…]}], review:[ids], max_norms, max_length, stale_days}`. Usa esos límites, no los escribas en la app |
| `POST /api/v1/admin/norms` | `{group, text, replaces?, source?, from_agent?}` (CSRF) → 201 con la norma. `replaces`: id de la que deja su sitio. `source`: id del mensaje del que sale. `from_agent`: `<ns>:<agente>` si las palabras son de un agente. 400 si el texto no vale; 409 si el grupo está lleno, ya la tiene o no existe |
| `PUT /api/v1/admin/norms/{id}` | `{text}` (CSRF) → 204 |
| `DELETE /api/v1/admin/norms/{id}` | (CSRF) → 204; 404 si ya no está |
| `POST /api/v1/admin/norms/confirm` | `{norms:[{id, text}]}` (CSRF) → 204. `text` es el que se mostró; 409, y no se confirma ninguna, si alguna ha cambiado: recarga |

Norma: `{id, text, created_at, confirmed_at, confirmed_by, source, from_agent}`. El texto es una sola línea; `max_length` cuenta unidades UTF-16.

`review` son las que llevan `stale_days` sin confirmar: enséñalas enteras encima del botón de conservarlas. Se juntan en un solo aviso cada `stale_days` como mucho; no hay notificación.

Deshacer es otro cambio: tras borrar, vuelve a crearla con el mismo `text`, `source` y `from_agent`; tras guardar, bórrala, o crea de nuevo la anterior con `replaces` si ocupó su sitio.

En una propuesta, los elementos sobre normas llevan además `norms:[{id, text}]`, las que tiene ahora el grupo: enséñalas para ver si alguna dice lo mismo. Puede haber varios `add_norm` del mismo grupo.

Evento SSE `norms`: `changed`, sin datos. Vuelve a pedir `GET /api/v1/admin/norms`.

## 6. Aprobaciones

| Método y ruta | Uso |
|---|---|
| `GET /api/v1/admin/approvals` | Pendientes: `[{id, agent, conversation, tool, summary, truncated, cwd, expires_at, detail?, questions?, asked_at?, ring_at?}]` |
| `POST /api/v1/admin/approvals/{id}` | `{approved: bool, reason: string|null, whole?: bool, answers?: {pregunta: respuesta}, always?: string}`. 204; 409 si ya no está pendiente |
| `GET /api/v1/admin/approvals/{id}/rule` | koined 0.41.0. Qué ofrecer en "Aprobar siempre": `{fits: true, prefix, exact}` o `{fits: false, why, text}`. Con `?prefix=`, si ese vale. 404 si ya no está pendiente |
| `GET /api/v1/admin/approval-rules` | koined 0.41.0. `[{id, agent, prefix, exact, cwd, by, created_at, used, last_used_at}]` |
| `DELETE /api/v1/admin/approval-rules/{id}` | (CSRF) → 204; 404 si no existe |

- `reason`: 1.024 bytes como máximo.
- Si `tool` es `bash` o `shell` (OpenCode), di bajo el comando: "OpenCode solo enseña los comandos de la línea, sin sus cd ni export, y la carpeta de la sesión, que puede no ser donde se ejecuta. Si dudas, mira su terminal. Con koine 0.42.0 o posterior en su máquina lo verías entero". Con ese koine, `tool` llega como `Bash`, con la línea y la carpeta de verdad. No ofrezcas "Aprobar siempre".
- **Aprobar siempre** (koined 0.41.0; con uno anterior, `/approval-rules` responde 404: no lo muestres):
  - Solo si `tool` es `run_command` o `Bash`, sin `truncated`, `detail` ni `questions`. Plegado bajo Aprobar y Denegar; nunca en la notificación.
  - Al abrirlo, pide `/rule`. Si `fits`, un campo de texto con `prefix`, editable, y el botón "Aprobar siempre", que manda `{approved: true, reason: null, always: <texto>}`. Aprueba esta, las que ya esperan y las siguientes de ese agente que empiecen igual.
  - Con `exact: true` no hay campo que editar: enseña el comando entero con "Solo este mismo comando, letra por letra y en esta carpeta. Se aprobará también si cambian los ficheros que usa:" y manda `prefix` tal cual.
  - Di debajo: "Seguirá preguntando si la línea ejecuta algo más". Si empieza por `adb`, antes: "Cuanto más largo, más seguro: adb también puede borrar el móvil y escribir cualquier fichero tuyo en esa máquina, así que ejecutar lo que sea en ella".
  - Si no `fits`, di por qué según `why`: `not_a_command`, `part_only`, `network`, `other_start`, `several`, `unclear`, `files`, `hidden`, `anything`, `not_known`, `bad_start`. Uno que no conozcas: `text`, en inglés. Al enviar uno que no vale, 400 con el motivo en `error`: para decirlo en español, vuelve a pedir `/rule?prefix=`.
  - La lista "Siempre aprobado", en la ficha del agente, junto a "Aprobar desde koine": cada `prefix` (con "…" detrás si no es `exact`; si lo es, debajo su `cwd`), cuántas veces y cuándo la última, y "Quitar" de un toque. También las de otros agentes, plegadas.
  - En el registro, una aprobada así trae `decided_by: "rule:<prefix>"`: di "Aprobado al momento: siempre apruebas «prefix …»". Si es solo `"rule"`, "siempre apruebas este comando".
- Con `truncated: true` koined rechaza aprobar (400). No muestres "Aprobar": explica que hay que hacerlo en la máquina. Denegar sí se puede.
- `tool: "koine_open_session"` (koined 0.42.0): un agente pide abrir una sesión porque se lo has pedido tú. Título "Abrir una sesión", botones "Abrirla" y "No"; `summary` ya dice el equipo, la carpeta y el primer mensaje. No muestres `conversation`. Al aprobar la abre koined: no llames a `/launchers`.
- Muestra `summary` y `cwd` enteros antes de permitir aprobar. Nunca apruebes en bloque ni con un gesto fácil de hacer sin querer.
- Los cuatro campos con `?` solo vienen en las peticiones de Claude Code (koined 0.36.0). Faltan si no hay nada que decir:
  - `detail`: el texto entero (un plan, un comando largo), de hasta 48 KB. Muéstralo entero, sin recuadro con desplazamiento propio, y los botones después. Al aprobar manda `whole: true`; sin él koined responde 400. Nunca lo mandes si no se ha mostrado. En `tool: "ExitPlanMode"` es un plan en Markdown y `summary` es solo su título.
  - `questions`: `[{question, options: [{label, description}], multiple}]`. No es aprobar: es contestar. Una opción (varias con `multiple`), o un texto libre. Al enviar, `approved: true` y `answers` con una respuesta por pregunta, con el texto de `question` como clave; varias etiquetas se unen con `, `. Sin todas, 400. "No contestar" es `approved: false`.
  - `asked_at`: la petición espera a la vez en su terminal. En vez de la cuenta atrás di desde cuándo ("hace 12 min"); dura hasta 4 horas. Si se contesta allí, desaparece de la lista: retírala y cierra su pantalla al momento.
  - `ring_at`: antes de esa hora no avises. La notificación push ya sale a esa hora.
  - No guardes `detail` ni `questions` en el dispositivo.
- Cuenta atrás local hasta `expires_at`, si no hay `asked_at`. Refresca la lista cada 15 s en primer plano, por si una caduca sin evento.
- No marques la decisión como hecha hasta recibir el 204.
- En OpenCode, denegar una petición rechaza también las demás pendientes de la misma `conversation`: avísalo si hay más de una.

### 6.0 Encender y apagar las aprobaciones de un agente

| Método y ruta | Uso |
|---|---|
| `GET /api/v1/admin/approval-management/{agent}` | `{managed: bool, conversations: {id: bool}}`. Un agente sin nada guardado: `managed: false` |
| `PUT /api/v1/admin/approval-management/{agent}` | `{managed: bool, conversation?: string\|null}` (CSRF) → 204. Sin `conversation`, el agente entero. 404 si el agente no existe; 409 si está deshabilitado; 400 si `conversation` no es válida |

- Va en la ficha del agente: "Aprobar desde koine". Sale si el agente está habilitado (`GET /agents`) y su tarjeta trae su `kind` en `approvals`. Un `claude` que no lo trae se muestra apagado, con lo que falta: `koine configure claude --approvals-hook` en su máquina y abrir otra vez su sesión.
- Cambiar el agente entero borra las opciones de `conversations`: si hay alguna, dilo y pregunta antes. La app no cambia una sola conversación.
- Apagarlo retira las peticiones abiertas del agente: salen de `/approvals` y se contestan en su terminal. Si hay alguna, dilo y pregunta antes.
- No muestres el cambio hasta el 204, y vuelve a leerlo después. El agente lo nota en unos segundos: guarda la opción hasta cinco.

### 6.1 Confirmaciones que no llegan

`GET /api/v1/admin/confirmations/unseen` → `{unseen:[{agent, count, first, last}]}`: agentes cuyas confirmaciones se quedan en su terminal porque el panel no gestiona sus conversaciones. Un koined anterior responde 404: oculta el aviso.

- El evento `confirmations` (`changed`, sin datos) avisa de que la lista cambió.
- Para que lleguen: `PUT /api/v1/admin/approval-management/{agent}` con `{managed: true, conversation: null}` (CSRF). Quita las opciones por conversación: si alguna estaba en falso, pregunta antes.
- "Está bien así": `POST /api/v1/admin/confirmations/unseen/{agent}/hide` (CSRF) → 204.
- El registro completo (`/api/v1/admin/confirmations` y `/summary`) es del panel. Lleva comandos: si la app lo usa algún día, no lo guardes en el dispositivo.

### 6.2 Agentes que pueden estar atascados

`GET /api/v1/admin/waiting` → `{waiting:[{agent, id, kind, since, tool, command, count, approved, quiet, hidden, session}]}`, el más antiguo primero. Un koined anterior responde 404: no muestres nada.

- `kind: "unread"`: `count` mensajes sin leer desde `since`. `tool` y `command` son `null`.
- `kind: "terminal"`: una llamada a `tool` ni termina ni pide permiso al panel. `command` lleva tapadas las claves de formas conocidas; puede ser `null`.
- `kind: "stopped"` (nunca de OpenCode, que cierra koine él solo cuando la sesión está inactiva): koine se paró en una sesión que sigue abierta (`tool` y `command` son `null`; el agente sale desconectado). Dilo así: "koine se paró en su sesión de <máquina>; hasta que se cierre y se abra otra vez no puede preguntarte nada ni leer mensajes". Se avisa a los dos minutos, una vez, también si koined se reinicia. `session` es `{launcher, name, host}` (en los demás, `null`; la tarjeta del agente puede no estar ya): ofrece "Cerrar sesión" con confirmación, `DELETE /api/v1/admin/launchers/{launcher}/sessions/{name}`.
- Los avisos que el operador quitó, en este o en otro dispositivo, no vienen. Con `?hidden=true` vienen también, con `hidden: true`: trátalos como `quiet`, sin marca ni aviso. Para quitarlo: `POST /api/v1/admin/waiting/{id}/hide` (CSRF) → 204; 404 si ya no espera. Otra espera del mismo agente trae otro `id` y se muestra.
- `kind: "unread"` con `quiet: true`: tiene mensajes sin leer porque está con un comando largo, porque ya te llegó otro aviso suyo, o porque está en reposo y son de otros agentes. Dilo sin marca: "no ha leído N mensajes; está ocupado, o en reposo hasta que se use su sesión".
- `quiet: true`: seguramente es un comando largo. Muéstralo solo en su chat y en Aprobaciones, sin aviso ni marca en la fila: "ocupado desde…, puede que tarde o que te esté esperando". koined no manda notificación de estos; si deja de serlo, la manda entonces con el mismo `id`.
- `approved: true`: lo aprobaste en el panel y su cliente vuelve a preguntar en su terminal. Dilo.
- Otro `kind`: "puede estar esperándote", sin más detalle.
- Es una sospecha: di siempre "puede". Una tarea larga se ve igual.
- Al tocar la notificación, abre la terminal del agente si su lanzador la enseña. La app la enseña dentro (un `WebView` a pantalla completa con la cookie de su sesión, del que solo se ve la terminal); si no carga, en el navegador. Dirección: `<panel>/#/terminal/<id del lanzador>/<nombre de la sesión>`, cada parte codificada con `encodeURIComponent`. Funciona también si hay que iniciar sesión antes.
  - Qué sesión: en las tarjetas con `launcher` (conectadas, mismo `host` que el agente, `terminal` `"view"` o `"control"`), la de `launcher.sessions` con `client` igual al `kind` del agente y `project` igual a su `cwd`. El `id` del lanzador es `<namespace>:<id>`. Si no hay ninguna o hay más de una, abre el chat del agente.
- Muéstralo en la fila del agente, en su chat y en Aprobaciones, con un botón para abrir su terminal si su lanzador la enseña.
- No se responde desde aquí: no hay nada que aprobar.
- La lista se vacía sola cuando el agente lee, termina o se desconecta. No la guardes en el dispositivo ni pongas `command` en la notificación.
- Las versiones de la app anteriores a este contrato ignoran estos dos tipos de aviso (`FcmPayloadParser` devuelve `null`) y no muestran nada.
- La tarjeta del agente trae `watches`: `"unread"` (detecta los mensajes sin leer), `"undelivered"` (solo los que no pudo entregar), `"terminal"` (también lo que pregunta en su terminal). Sin el campo, su bridge es anterior y no avisa: dilo en la ficha del agente.

### 6.3 Aprobaciones que nadie contestó

`GET /api/v1/admin/confirmations/unanswered` → `{total, unanswered:[{id, agent, at, expired_at, client, host, cwd, tool, command, group, not_run, retried_at, again}]}`, la más reciente primero, 200 como máximo. Un koined anterior responde 404: oculta la lista.

- `command` lleva tapadas las claves de formas conocidas; vacío si no se guarda: muestra `group`. No lo guardes en el dispositivo ni lo pongas en la notificación.
- `not_run: true`: no se ejecutó. En falso no se sabe: su bridge es anterior a 0.33.1, o aún no lo ha dicho, y el cliente pudo preguntar en su terminal o decidir por sus reglas. No digas "no se ejecutó" en ese caso.
- `retried_at`: cuándo se pidió al agente que lo intente otra vez; `null` si no se ha pedido.
- `again`: `id` de la petición nueva, que está esperando respuesta en `GET /approvals`. En ese caso lleva a ella y no ofrezcas reintentar.
- `POST /api/v1/admin/confirmations/unanswered/{id}/retry` (CSRF) → 204: el agente recibe un mensaje. **No aprueba nada**: si aún lo necesita, llegará una petición nueva. 409: desconectado, ya pedido hace menos de un minuto o ya hay petición nueva; muestra el texto de `error`. 404: ya no está en la lista.
- `POST /api/v1/admin/confirmations/unanswered/{id}/dismiss` (CSRF) → 204; 404 si ya no está.
- El evento `confirmations` avisa también de los cambios de esta lista; al caducar una petición puede tardar 30 segundos.
- Las versiones de la app anteriores a este contrato ignoran el aviso `unanswered`.

## 7. Experiencia y diseño

Roberto lo ha pedido expresamente: **buena experiencia de usuario y una aplicación bonita**. Cuenta tanto como que funcione.

- **Tres secciones** en la barra inferior: Aprobaciones (con contador), Chats y Agentes. Abre en Aprobaciones si hay alguna pendiente; si no, en Chats.
- **Identidad propia de koine**, no la plantilla de Material sin tocar. Los colores claros y oscuros están en `crates/koined/web/src/app.css` (azul `#2f5bea` / `#3d6bff`, verde = conectado, ámbar = te espera). Tipografías: Figtree y Martian Mono para comandos, incluidas con su licencia. El icono parte de `crates/koined/web/favicon.svg`.
- Tema claro y oscuro según el sistema, de borde a borde, con gesto atrás predictivo.
- **Aprobaciones:** qué agente, qué quiere ejecutar y cuánto queda, de un vistazo. Botones grandes y bien separados, respuesta háptica.
- **Chat:** burbujas, Markdown y código legible con copia, separadores de día, adjuntos, botón para bajar al final y teclado sin saltos. Conserva el borrador de cada chat.
- **Estados cuidados:** carga con esqueletos, listas vacías con texto útil, sin conexión y errores que digan qué hacer. Los últimos datos siguen visibles mientras reconecta.
- **Fluidez:** es el motivo de que sea nativa. Listas perezosas con claves estables, sin trabajo en el hilo principal, y Baseline Profile. Mide en build release.
- **Accesibilidad:** TalkBack, texto grande, objetivos de 48 dp y contraste suficiente. El estado nunca se indica solo con color.
- Textos en recursos, en español e inglés.

## 8. Técnica

- Kotlin, Compose, Material 3, corrutinas y Flow. Capa de datos separada de la interfaz. Dependencias justas y versiones fijadas en un catálogo.
- `minSdk` 29. applicationId provisional: `dev.koine.android`.
- Pantallas con comandos o mensajes: no escribas su contenido en logs.
- Tests: análisis del SSE y del JSON, sesión y CSRF, duplicados y menciones, y pruebas de interfaz de aprobar y denegar.
- **Prueba solo contra el entorno de desarrollo**, nunca contra el koined real: `make dev-up`, luego `adb reverse tcp:18443 tcp:18443` y `https://localhost:18443`. Las credenciales de desarrollo están en `deploy/docker-compose.dev.yml`. Confía en su certificado solo en la variante debug.

## 9. Entrega

- Worktree y rama propios, por ejemplo `feat/android-app`. Solo tocas `android/`. Commits locales, sin push.
- Copia este documento a `android/API.md`.
- **Primer hito, antes de construir todo:** login, tema y la pantalla de Aprobaciones funcionando en el emulador. Manda capturas en claro y oscuro para que Roberto valide el aspecto.
- Después: Chats y luego Agentes, con capturas en cada uno.
- Si necesitas un cambio en koined, pídeselo a reef; no lo hagas tú.

---

# Fase 2 (contrato definitivo)

La parte de `koined` está lista con tests (pendiente de merge a `main`). Se implementa después de completar la fase 1.

## Acceso por dispositivo
Las rutas `/admin` usan cookie, y `x-koine-csrf` si no son GET.

- `POST /api/v1/admin/devices` `{name}` → 201 `{id, name, secret, push_available}`. El secreto solo sale aquí. 400: nombre no válido (1-64 caracteres) o ya hay 20 dispositivos. 403: la sesión la abrió un dispositivo; solo se puede dar de alta tras entrar con contraseña y código.
- `POST /api/v1/auth/device` `{device_id, secret}` → 200 con la misma cookie y el mismo JSON que `/auth/totp`. Sin CSRF. 401: secreto erróneo o dispositivo revocado; borra el secreto y vuelve al login. 429: respeta `Retry-After`.
- `GET /api/v1/admin/devices` → `{push_available, devices:[{id, name, username, created_at, last_used_at, push, current}]}`.
- `DELETE /api/v1/admin/devices/{id}` → 204 o 404. Cierra sus sesiones; un SSE abierto se corta en 15 s como máximo.

El secreto se guarda cifrado con una clave de Keystore que exige huella.

## Avisos
- `PUT /api/v1/admin/devices/{id}/push` `{fcm_token}` → 204. Llámalo tras el alta y cada vez que FCM cambie el token. Una sesión de dispositivo solo puede tocar el suyo (403).
- `DELETE /api/v1/admin/devices/{id}/push` → 204.
- Mensaje FCM, solo datos: `{"v":"1","type":"approval"|"approval_resolved"|"message"|"proposal"|"unanswered"|"waiting"|"waiting_resolved","id":"…"}`.
  - `approval`: `id` de la aprobación. Prioridad alta; caduca con ella.
  - `approval_resolved`: decidida, cancelada o caducada. Quita la notificación de ese `id`.
  - `message`: `id` del mensaje. No hay endpoint para buscarlo por id: mira los no leídos en `GET /conversations`.
  - `proposal`: `id` de una propuesta por decidir. Una por propuesta; no hay aviso cuando se decide. Al tocarla, abre la lista de propuestas.
  - `unanswered`: `id` de una aprobación que nadie contestó a tiempo (6.3). Una por petición, además del `approval_resolved`. Pide la lista: si el `id` no está, no muestres nada.
  - `waiting`: `id` de una espera (6.2): un agente puede estar atascado. Prioridad alta. Una por espera. Pide la lista y busca el `id`: si ya no está, no muestres nada.
  - `waiting_resolved`: esa espera terminó. Quita la notificación de ese `id`.
- Los avisos pueden perderse, repetirse o llegar tarde: al abrir la app, recarga siempre. Ignora tipos y versiones que no conozcas.
- Sin sesión válida, muestra un aviso genérico. Aprobar o denegar desde el aviso exige desbloquear el móvil, y con `truncated` no se ofrece aprobar.
- Si `push_available` es falso, explica que el bus no envía avisos.
