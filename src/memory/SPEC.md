---
id: core-memory
type: submodule-design
title: Memory
parent: module-core
status: draft
---

## Responsibility

Store and recall project and user notes. Own note validation, storage, search,
area-based recall for briefs and the memory CLI/API operations.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `src/memory/`: note model, storage, recall, CLI and tracking rules.
- `src/daemon/memory.rs`: memory HTTP handlers and brief recall integration.

## Interfaces

Board supplies spec IDs and task ancestry for area recall. Agents and sessions
uses recalled notes in briefs. HTTP API and CLI expose operations; App Settings
displays and edits notes. Configuration controls scope and tracking.

## Invariants

- Project notes and user notes retain their separate stores and scope.
- Validate notes before saving and confine file access to the note store.
- Recall uses task area/ancestry and bounded selections rather than injecting
  the entire store. Stored notes are context, not instructions.
- Feature splits do not rewrite existing note areas; new notes may name the
  new feature IDs. Tracking edits only its managed git-exclude block.
