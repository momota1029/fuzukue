---
name: paper-structure
description: Design or reassess the whole-paper architecture of a mathematical manuscript from its question, results and proofs, with section roles and dependency-safe reading routes; not introduction-only work or prose rewriting.
---

# Mathematical paper structure

Use this skill for a new paper's architecture, an existing paper's structural
diagnosis, or a proposed merge, split or relocation of sections. Infer the
reader and requested artifact from the task. A review produces a report; a
design produces a concrete outline. When manuscript edits are requested,
[paper-writing](../paper-writing/SKILL.md) owns those edits. Read the introduction for the central question, stakes and order of explanation. Check mathematical validity through the actual proof evidence.

## Recover the paper's argument

Read the abstract and current section openings before author explanations or
plans when assessing an existing draft. Record the question and argument they
actually convey. Then inspect the main statements, decisive proof steps and
relevant source evidence. Compare this recovered route with the intended one;
record missing mathematical bridges as gaps rather than inventing results to
make an outline work. If only notes exist, anchor the outline to established
results and explicitly conditional or open ingredients.

Check the outline and source order against the actual manuscript. For fuzukue decks, read the section tree and the relevant card sources, including separated statements and proofs. For hand-authored TeX follow the literal includes; for Markdown use the heading order. Use page and statement locators for a PDF-only source.

Identify the central question, the exact result answering it, the mechanism
that makes the answer possible, inherited ingredients, and the decisive
obstruction or proof obligation. Check the scope of each result and its role
in the final argument. For substantive new outlines, verify the positioning against primary sources where the contribution depends on it.

## Separate logical order from reader order

Trace definitions, hypotheses and load-bearing results through their actual
applications. Distinguish a hard prerequisite from a motivating example,
preview, or forward reference. A main theorem may be announced before its
proof or technical setup when its statement is interpretable and the later
route is explicit. The proof must still have all of its prerequisites available
or precisely signposted; a dependency cycle needs a mathematical repair.

Use the deck's card dependencies and `card_context` to check hard prerequisites and downstream uses. An outline should respect prerequisites while keeping an explicit reading route for announced results.

Place each lemma immediately before its first use, so that the reader sees it
applied right after reading it; do not stock single-use lemmas in a
preliminaries section or an appendix. A tool used in several sections stands
before its first use, and a short argument used once is better kept inside the
proof that needs it. The exception is a section of devices for the main proof:
the result the main proof applies closes that section, and the lemmas before it
are again ordered by first use. A tool that several steps of the main proof
apply may also stand in that section, before the results that serve it.

Keep a reduction next to the result it serves. A normalization or "without loss
of generality" step on which a main result relies goes in a remark right after
that result, with the hypotheses stated in the reduced form; later uses cite
the remark. Do not leave such a reduction in a preliminaries section far from
the statement.

A preliminaries section holds definitions, notation and recalled standard
facts with references, in the manner of the target corpus; it does not hold
substantive new proofs. An argument the main proof relies on belongs in the
section of devices, as a lemma with its proof.

Choose section boundaries by a change in mathematical job: setting up an
interface, exposing an obstruction, proving the decisive estimate, deriving
the main theorem, or testing its scope. Keep a short argument with its use
when separation would add needless navigation; isolate reusable technical
machinery when that clarifies the main route. An appendix can hold secondary
detail with an explicit access path. Keep essential hypotheses, meaning and
the main mechanism visible on the main reading route.

## Produce a reviewable architecture

Give a brief argument spine, followed by the proposed section sequence. For
each section, state its **purpose, inputs, outputs, and next use**. Explain
consequential placements from the actual proof or reader need, rather than a
generic introduction/preliminaries/results template. Name the intended entry
point for the target reader and any optional technical route.

For an existing manuscript, map **current sections or passages → proposed
homes**, including retained material, merges, splits, relocations and suggested
cuts. Identify the concrete failure each material move fixes and the setup or
cross-references it must carry. A report-only request stops at this proposal.
Within authorized manuscript editing, apply the map through `paper-writing`
and recheck affected statements, definitions, citations and dependency routes.

Separate essential structural repairs from optional alternatives. If two
orders serve different audiences, explain that tradeoff without forcing a
single universal order. Finish with unresolved proof/positioning dependencies
and the inspected scope. Never present an attractive outline as evidence that
the paper's central claim has been proved.
