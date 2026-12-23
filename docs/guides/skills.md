# Skills

Hilo discovers portable Agent Skills stored as directories containing
`SKILL.md`. A skill starts with YAML frontmatter containing a `name` and a
`description`:

```markdown
---
name: rust-review
description: Review Rust changes for correctness and project conventions.
---

# Rust review

Inspect the diff, check error handling, and report concrete findings first.
```

Put skills in any of these locations:

- `~/.agents/skills/<skill-name>/SKILL.md`
- `~/.config/hilo/skills/<skill-name>/SKILL.md`
- `<project>/.agents/skills/<skill-name>/SKILL.md`
- `<project>/.hilo/skills/<skill-name>/SKILL.md`

Project skill directories are also searched in ancestor directories. Hilo
loads the skill name and description into context, while keeping its full
instructions out until the skill is used. In the TUI, run `/skills` to open the
picker, or invoke a skill directly with:

```text
/skills rust-review inspect the current changes
```

Typing `/skills ` also filters discovered skill names in the command palette.
Selecting a skill from the picker inserts `/skills <name> ` into the composer.

Set `disable-model-invocation: true` in frontmatter to omit that skill from the
model-visible catalog. It remains available for explicit `/skills <name>` use.

Hilo currently reads simple single-line `name`, `description`, and
`disable-model-invocation` frontmatter fields. Malformed skills are skipped
with a diagnostic warning.

## Instruction files, project memory, and pinned files

Project instructions are loaded hierarchically into the model context:

1. Global files: `~/.hilo/AGENTS.md` and `~/.config/hilo/AGENTS.md`.
2. Instruction files (`AGENTS.md`, `.hilo/AGENTS.md`) in parent directories up
   to the nearest Git root, parents first.
3. Project root files: `AGENTS.md`, `.hilo/AGENTS.md`, `HILO.md`, and
   `.hilo/HILO.md`. `HILO.md` files are marked as durable project memory.
4. Nested `AGENTS.md` files under subdirectories, sorted by path.
5. Files listed in `.hilo/pinned`, included verbatim as pinned context.

Instructions and pinned files are capped to a safe size so large repositories do
not crowd out the conversation. Use `/init` to create a starter `AGENTS.md` from
the detected project layout and commands (it never overwrites an existing
file). Use `/pin <path>` and `/unpin <path>` (in the TUI or `hilo chat`) to add
or remove repository files from `.hilo/pinned`; paths must resolve inside the
repository. Changes through `/init`, `/pin`, and `/unpin` reload resources
immediately.

## Reloading skills and instructions

Hilo scans instruction files (`AGENTS.md`, `.hilo/AGENTS.md`), `HILO.md`,
`.hilo/pinned`, and skill directories when the application starts. After adding, editing, or removing
skills or instruction files while Hilo is running, type `/reload` (in the TUI
or the interactive CLI) to rescan them from disk. The new catalog applies to
subsequent turns without restarting or losing the current session; skills that
were removed are no longer offered, and edited instruction files are read again.
