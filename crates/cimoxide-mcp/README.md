# cimoxide-mcp

`cimmcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server for ENTSO-E
**CGMES** and **Network Code** RDF/XML, built on
[cimoxide](https://github.com/m-mirz/cimoxide). It lets an LLM chat answer questions about
a model: which generators a model has and their set points, why an object fails
validation, what a CIM class or attribute means.

Its tools read; `export`, `edit` and `convert` write files, inside the workspace, over existing
ones only when told to and never over a model set's own files:

| Tool | |
|---|---|
| `list_model_sets` | directories holding CIM files, with each file's profiles |
| `summary` | a model set's files, model headers and object counts by class |
| `find_objects` | search by class (abstract classes included), name/mRID text and attribute value |
| `get_object` | one object's fields, references resolved, what references it, and the files that define or describe it |
| `validate` | the ENTSO-E SHACL and SPARQL rules, as `cimox validate` runs them |
| `conflicts` | objects more than one file defines, and objects the files type with unrelated classes |
| `sparql` | a SPARQL query over the merged CGMES data |
| `export` | one profile (CGMES or NC) or the whole set as RDF/XML, as `to_xml_for_profile` / `to_xml` write it; or every decoded object as JSON |
| `edit` | update, copy, create and delete objects, and write the result as `export` does |
| `describe_class` | definitions of classes, attributes and enumerations from the ENTSO-E vocabulary |
| `convert` | a MATPOWER case (`.m`), UCTE-DEF file (`.uct`), PSS/E file (`.raw`, `.rawx`), PowerFactory DGS file (`.dgs`), PowSyBl IIDM file (`.xiidm`, `.jiidm`), pandapower network (`.json`) or directory of CGMES 2.4.15 files converted to CGMES 3.0, its profiles written into a directory the other tools then read as a model set, with the conversion's notes |

A model set is every CIM XML file in one directory (`path`), or the files and directories
listed in `files`, for a model whose files lie apart (an IGM with its boundary and common
data). `--dir <path>` (else
`CIMOXIDE_MODEL_DIR`, else the working directory) is where relative paths resolve.
`--set-file <path>` names a JSON file, `{ "files": [path] }`, listing the set a tool reads when
given neither `path` nor `files`; it is read on every call. VS Code's extension keeps the model
set chosen there.

## Install

On Linux x86_64, with [uv](https://docs.astral.sh/uv/), nothing needs installing first;
clients start it as

```
uvx --from cimoxide-mcp cimmcp --dir /path/to/models
```

or install it once with `uv tool install cimoxide-mcp` (or `pipx install cimoxide-mcp`) and
run `cimmcp`. PyPI carries a wheel for Linux x86_64 only; elsewhere use one of the following. It
is also on crates.io (`cargo install cimoxide-mcp`) and bundled in the
[VS Code extension](https://marketplace.visualstudio.com/items?itemName=m-mirz.cimoxide).

## Configure a client

Claude Code (servers start in the project directory, so `--dir` can be left out):

```
claude mcp add cimoxide -- uvx --from cimoxide-mcp cimmcp
```

Codex (`~/.codex/config.toml`):

```toml
[mcp_servers.cimoxide]
command = "uvx"
args = ["--from", "cimoxide-mcp", "cimmcp", "--dir", "/path/to/models"]
```

Claude Desktop, Cursor, Windsurf, Antigravity and most others take an `mcpServers` block:

```json
{
  "mcpServers": {
    "cimoxide": {
      "command": "uvx",
      "args": ["--from", "cimoxide-mcp", "cimmcp", "--dir", "/path/to/models"]
    }
  }
}
```

RDFS and SHACL, with its SPARQL rules, can be loaded at runtime instead of the built-in tables with
`CIMOXIDE_PROFILES` in the server's environment.
