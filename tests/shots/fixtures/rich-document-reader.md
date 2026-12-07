<fuzukue:reader title="Reading the arithmetic mean" controls="true" typography="serif" paper="warm">
<fuzukue:views>
<fuzukue:view label="Arithmetic mean" current="true" />
<fuzukue:view label="Additional example" target="reader-linked.md#extra-example" />
</fuzukue:views>

A short guide to the statement, its proof, and an exact example.

<fuzukue:markdown id="proof-link">
[Follow the algebra in the proof](#expansion)
</fuzukue:markdown>

<fuzukue:filters title="Reading topics">
<fuzukue:filter tag="statement" label="The general statement about equal distances from the two endpoints to their arithmetic mean" />
<fuzukue:filter tag="example" label="Example" />
</fuzukue:filters>

<fuzukue:section id="overview" title="1. The statement" tags="statement">
For real numbers $a$ and $b$, the distance from each endpoint to their arithmetic mean is the same.

$$
m = \frac{a+b}{2}, \qquad m-a = b-m
$$

| Symbol | Meaning |
| --- | --- |
| $a$, $b$ | The two endpoints |
| $m$ | Their arithmetic mean |
</fuzukue:section>

<fuzukue:section id="proof" title="2. The proof">
The key step is to rewrite both sides over the same denominator.

<fuzukue:details id="proof-details" title="Algebraic derivation">
<fuzukue:markdown id="expansion">
Subtract $a$ from the mean and subtract the mean from $b$.

$$
m-a = \frac{a+b-2a}{2} = \frac{b-a}{2},
\qquad
b-m = \frac{2b-a-b}{2} = \frac{b-a}{2}.
$$

Both expressions reduce to the same value.
</fuzukue:markdown>
</fuzukue:details>
</fuzukue:section>

<fuzukue:section id="appendix" title="3. Worked example" tags="example">
For endpoints $2$ and $8$, the mean is $5$. Both distances are $3$.

| Quantity | Value |
| --- | ---: |
| Left endpoint | 2 |
| Mean | 5 |
| Right endpoint | 8 |

Return to [the statement](#overview) to compare the example with the general claim.
</fuzukue:section>
</fuzukue:reader>
