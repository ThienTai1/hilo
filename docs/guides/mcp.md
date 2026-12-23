# MCP servers

Hilo can connect to MCP servers over local stdio or Streamable HTTP. Server
definitions live in the Hilo config file. Hilo creates its default config on
first launch using the operating system's config directory. Credentials should
be referenced through environment variables; Hilo does not install MCP servers.

    [[mcp.servers]]
    name = "local-notes"

    [mcp.servers.transport]
    type = "stdio"
    command = "your-mcp-server"
    args = ["--vault", "/path/to/vault"]

    [mcp.servers.transport.env]
    NOTES_TOKEN = "${NOTES_TOKEN}"

For a remote server, use Streamable HTTP and map the header to an environment
variable:

    [[mcp.servers]]
    name = "remote-tools"

    [mcp.servers.transport]
    type = "streamable_http"
    url = "https://example.com/mcp"

    [mcp.servers.transport.header_env]
    Authorization = "REMOTE_MCP_TOKEN"

Start Hilo and use:

- /mcp to connect configured servers and list discovered tools.
- /mcp on mcp__server__tool to enable a tool for the current session.
- /mcp off mcp__server__tool to disable it.
- /mcp import-codex to import compatible entries from ~/.codex/config.toml.
- /mcp setup google-calendar, /mcp setup notion, or /mcp setup obsidian for service notes.

MCP tools are disabled by default. Enabled calls still pass through Hilo's
permission prompt. Choosing “always allow” applies only to the current session;
choosing “always allow and save” writes a persistent rule for that tool and
risk to `[[permissions.rules]]` in config.

## Service setup notes

- **Google Calendar:** configure and authorize Google's remote MCP server
  outside Hilo first. Its official server uses OAuth, which Hilo does not
  perform yet. Then add the server URL and credential references to Hilo.
  See [Google's setup guide](https://developers.google.com/workspace/calendar/api/guides/configure-mcp-server).
- **Notion:** configure an MCP server and its integration token according to
  that server's instructions. Put the token in an environment variable and
  reference it from the server configuration.
- **Obsidian:** install and configure an MCP server/plugin that exposes stdio
  or Streamable HTTP. Keep any local API token in an environment variable.

/mcp import-codex imports server command, arguments, URL, and environment
variable references. It refuses literal values in a Codex env table so that
credentials are not copied into the Hilo config file.
