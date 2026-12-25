## General

- Built-in over External
- Convention over Configuration
- History in Git over History in Docs
- No comments
- Prevention over Handling

## Repository

- Only what builds, tests, runs, or defines the product enters Git
- Agent artifacts stay out of Git: designs, reviews, logs, mockups
- Implement in a worktree under `.claude/worktrees/`
- Merge commits over Squash merges
- Every commit explains why
- Every commit lists the known limits it accepts

## Process

- No feature without an approved user story
- Owner approves an interactive mockup before frontend implementation
- Every limit a user can hit comes from an approved user story

## Build

- Build speed over Runtime performance
- Opt-in features over Default features

## Frontend

- Works without JavaScript, enhanced with it
- Every app follows @DESIGN.md

## Database

- Design for slow storage: reading few pages over fast queries on a warm cache
- SQLite over Database servers
- Plain SQL migrations over Migration DSL
- Forward-only migrations
- `user_version` over Migration tables

## Runtime

- Graceful shutdown: on SIGTERM or Ctrl-C, stop accepting requests, finish open ones within 5 seconds, then exit

## Security

- Passwords hashed with Argon2id using library defaults
