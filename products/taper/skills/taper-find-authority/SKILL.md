---
name: taper-find-authority
description: Identify the local authority or court responsible for a matter and check the geographic and legal basis of the assignment.
---

# Find the competent authority or court

For an administrative office, call `place_resolve` with `purpose=authority`. Use the name, postal code or municipality code. When several places match, use the user's locality to select one. Call `competence_resolve` with the returned `place_id` and office `kind`. Follow the assignment to `authority_detail` with its `authority_id`. Carry forward the returned `snapshot_id` where supported.

Read `resolved` for the primary office and `filing_offices` for the desks that take and forward an application. Preserve `caveats`, `critical_warning` and any `unresolved_facts`. For `ambiguous_identity`, report the candidates and the missing fact needed to choose among them. At `resolution_level=provider` or `administration` the local branch can still be unknown.

Check `service_role` and `service_review.scope_de` when present. A `casework` desk can handle the application on behalf of a different legal provider. Check the precise benefit and exceptions for a `delegate`. Use `related_offices` to explain other listings, such as a parent administration or a provider that decides objections. For multiple benefit alternatives use the corresponding entry in `service_reviews` for each kind and retain `needs`. Check the full list of `sources` in that review before asserting a legal mandate.

Prefer `resolved.service_contact` for this matter and municipality. For `candidates`, keep each `service_contact` with its office. A shared mailbox does not determine the branch. Check `visiting_address` and `other_visiting_addresses` against the stated scope. They can differ from the main office address in `authority_detail`. Keep `postal_address` separate from visiting addresses. When there are several `service_locations`, check the territorial evidence before selecting one. Label `body.administration` as a general contact. When `email_scope=administration`, label the main `email` as a general inbox even on a department card. A listed mailbox alone gives no assurance that a particular filing channel is accepted.

When `unresolved_facts` includes `delegated_benefit_scope`, check the benefit and the exceptions in `territory_review.scope` before identifying the decision maker for this specific case.

For a court, resolve the place with `purpose=court`. Use that court-register place ID and the legal `matter` in `court_chain`. Open `court_detail` for the relevant court. Check the specific act, procedural stage and remedy before naming the court for a filing.

Give the office or court, the territory, the source of its assignment and the observation date. Identify any inference, exception or gap in the register. A `current_only` result describes the latest observations in the snapshot. It cannot establish historical competence.
