# Adversarial review

Review the interview's artifact. Delegate adversarial review to at least one fresh-context, read-only subagent unless the user explicitly requests a lead-only review. Follow the applicable delegation rules. Give each reviewer a bounded scope, the artifact path, and relevant evidence. Request concrete objections with supporting evidence. If a required reviewer is unavailable, report the check as blocked.

The lead verifies each finding. Resolve it directly when the fix follows from verified evidence or an accepted decision. Use routine defaults when the choice has no material effect on the outcome. If a finding reopens a ready artifact, persist `State: exploring` and append a timestamped `R:` entry with the reason before any repair, even if the repair is immediate.

Record material choices that evidence and accepted decisions leave open under `Open points`. Wait for the user's answer before settling them. Recheck prerequisites for `Next question` and any new decisions. Keep `Next question` first if it still applies. Otherwise, ask about the most consequential decision the user can answer now.

Record accepted trade-offs as decisions. Reapply the readiness criteria after addressing the findings. A review with no material findings leaves a ready artifact ready.

After review, report the current state. Briefly summarize material corrections and what justified them. List all verified open points as statements and persist them in the brief. If user input is needed, end with the next question under the interview rules.
