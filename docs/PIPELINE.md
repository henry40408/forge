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
   - List every open question; the owner answers them before review.
   - Back the design's claims with checks reviewers can run.
   - Separate High models review it adversarially against the user stories and principles.
   - Frontend work includes an interactive mockup. Stop until the owner approves it.
3. Implement (Medium)
   - Split the design into tasks.
   - Low subagents implement and test each task.
4. Review (High)
   - Separate High models review the result adversarially against the design, user stories, and principles.
   - Return to Implement when findings exist. After 2 failed rounds, stop and ask the owner.
5. Deliver (Medium)
   - Report the result to the owner.

## Review

- Risky changes get one reviewer per concern, in parallel: security, data, interface. e.g. migrations, auth, sanitizing
- Other changes get one reviewer.
- Reviewers run the design's checks and the tests before reading code.
- From the second round, review only the previous findings and what changed.

## Agents

- Every browser or server step has a time limit; after two failures, skip it and report it unverified.

## Shortcuts

- Changes without behavior change run Implement and Deliver only. e.g. typos,
formatting, renames.
- Bug fixes within an approved user story skip Design.
- All other changes run every step.
