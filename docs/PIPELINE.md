# Pipeline

## Levels

- Low: small, fully specified tasks. e.g. Haiku, GPT Luna
- Medium: default. e.g. Sonnet, GPT Terra
- High: design and review. e.g. Opus, GPT Sol

## Steps

1. Analyze (Medium)
   - Map the request to approved user stories.
   - Stop and ask the owner when no story matches.
2. Design (High)
   - Write the design.
   - List every open question with a recommended answer; review starts at once and assumes the recommendations.
   - Back the design's claims with checks reviewers can run.
   - For untrusted input, set time and memory limits for every step that processes it, and state which attacks are accepted.
   - Separate High models review it adversarially against the user stories and principles.
   - Frontend work includes an interactive mockup.
   - After review, stop once: the owner answers the questions, approves any mockup, and commits any docs changes.
3. Implement (Medium)
   - Split the design into tasks.
   - Write shared signatures, markup, and field names into one file before subagents start.
   - Copy its texts and markup from the approved mockup, and name one owner for every existing test file the change breaks.
   - Low subagents implement and test each task.
   - A large task gets two subagents in parallel: one writes the tests from the design, one writes the code.
   - Split tests that cover several modules among parallel subagents, each in its own worktree.
   - The coder adds no tests of its own; missing tests go back to the test writer.
   - Once the code is in, a separate agent breaks it once per rule, in parallel with review, and shows that a test fails.
   - Each break runs only the tests of the changed module; run the full suite only when none fails.
   - Before review, the coder runs every check in the design that needs no image build.
4. Review (High)
   - Review starts when the code is done; it does not wait for the tests.
   - Separate High models review the result adversarially against the design, user stories, and principles.
   - Return to Implement when must-fix findings exist. After 2 such rounds, stop and ask the owner.
   - When a round has no must-fix findings, fix the rest, run the affected checks again, and deliver without another round.
   - Fixes that only touch tests skip the next round when breaking the rule makes them fail.
5. Deliver (Medium)
   - Report the result to the owner.
   - Propose edits to this file or PRINCIPLES.md that would have made the round faster, as a diff, with the evidence: rounds, failures, rework.

## Review

- Risky changes get one reviewer per concern, in parallel: security, data, interface. e.g. migrations, auth, sanitizing
- Other changes get one reviewer.
- Reviewers run the design's checks and the tests before reading code.
- From the second round, review only the previous findings and what changed.
- Each reviewer works in its own worktree and leaves tracked files unchanged.

## Agents

- Every command has a time limit; after two failures, skip it and report it unverified.
- Each round starts a fresh agent; agents hand off through files, not by resuming.
- Performance experiments use release builds.
- Database experiments start with a cold cache and count the pages read.
- Build time compares rebuilds of the changed crates on an idle machine.

## Shortcuts

- Changes without behavior change run Implement and Deliver only. e.g. typos,
  formatting, renames.
- Bug fixes within an approved user story skip Design.
- All other changes run every step.
