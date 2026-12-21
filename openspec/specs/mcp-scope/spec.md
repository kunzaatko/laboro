# mcp-scope Specification

## Purpose

Limiting `laboro mcp` to chosen collections and their subcollections, so that every tool answers as if the library held only them.

## Requirements

### Requirement: The MCP server SHALL be scopable to collections
`laboro mcp --scope <collection>` (repeatable) or the `LABORO_MCP_SCOPE` variable (comma-separated) SHALL limit the server to the named collections, by key or unique name, and their subcollections. The flag SHALL win over the variable. An unknown or ambiguous name SHALL fail the start. The CLI commands SHALL NOT be affected.

#### Scenario: Scoped by name
- **WHEN** `laboro mcp --scope Thesis` starts and "Thesis" has the subcollection "Chapter 2"
- **THEN** items in "Thesis" or "Chapter 2" are in scope and no other items are

#### Scenario: Unknown collection
- **WHEN** `LABORO_MCP_SCOPE=Nope` names no collection
- **THEN** the server does not start and the error names "Nope"

### Requirement: Scoped tools SHALL answer as if the library held only the scope
While scoped, every tool and resource SHALL behave as if the library held only the items and collections in scope: searches, item and tag listings and semantic search SHALL return only items in scope, collection listings SHALL be rooted at the scoped collections, and an out-of-scope item, attachment or collection SHALL answer as not found. A child item SHALL be in scope when its parent is. Semantic search hits SHALL also be checked against current collection membership.

#### Scenario: Keyword search
- **WHEN** a scoped agent searches for a title that matches one item inside and one outside the scope
- **THEN** only the item inside is returned and the total counts only items in scope

#### Scenario: Out-of-scope key
- **WHEN** a scoped agent reads an item or document by the key of an item outside the scope
- **THEN** the tool answers that the item was not found

#### Scenario: Semantic search after a move
- **WHEN** an indexed paper was moved out of the scoped collections after the last sync
- **THEN** semantic search does not return it

### Requirement: Scoped writes SHALL stay within the scope
While scoped, every write target SHALL be in scope, else the operation SHALL fail as not found. New items and collections, including items added by identifier, SHALL be filed into the first scoped collection unless the operation names only in-scope collections. A write SHALL NOT remove an item's last in-scope collection, and the scoped collections themselves SHALL NOT be moved or trashed.

#### Scenario: Creating an item
- **WHEN** a scoped agent creates an item without collections
- **THEN** the item is created in the first scoped collection

#### Scenario: Editing outside the scope
- **WHEN** a scoped agent patches an item outside the scope
- **THEN** the operation fails as not found and nothing is written

### Requirement: A scoped agent SHALL be told only that it is scoped
While scoped, the server instructions SHALL say that the library is limited to a set of collections, that nothing outside it exists for the session and that the tools are used as usual, without listing the collections.

#### Scenario: Instructions
- **WHEN** a client initializes a scoped server
- **THEN** the instructions contain the scope paragraph, and an unscoped server's do not
