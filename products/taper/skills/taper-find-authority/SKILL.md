---
name: taper-find-authority
description: Identify the local authority or court responsible for a matter and check the geographic and legal basis of the assignment.
---

# Find the competent authority or court

For an administrative office, call `place_resolve` with `purpose=authority`. Use the name, postal code or municipality code. When several places match, use the user's locality to select one. Call `competence_resolve` with the returned `place_id` and office `kind`. Follow the assignment to `authority_detail` with its `authority_id`. Carry forward the returned `snapshot_id` where supported.

For a court, resolve the place with `purpose=court`. Use that court-register place ID and the legal `matter` in `court_chain`. Open `court_detail` for the relevant court. Check the specific act, procedural stage and remedy before naming the court for a filing.

Give the office or court, the territory, the source of its assignment and the observation date. Identify any inference, exception or gap in the register. An address can be reported separately when needed for correspondence.
