Yumark is the markup for writing documents in Yulang. In Fuzukue, open **Writing**, choose **New document**, then **Show code**. Replace the contents of the new document with this example.

```yulang
use std::mark::format::*
use std::mark::typeset::*
use std::mark::*
use std::mark::article::*

write_article manuscript::get()

...

# Expanding a square

A square of side $a + b$ has area

$$(a + b)^2 = a^2 + 2 a b + b^2$$
```

The `...` line separates the Yulang setup from the body. In an existing article, keep the setup and copy only the heading and the text below it. Start a heading with `# ` and separate paragraphs with a blank line. Use `$…$` for inline math and `$$…$$` for a displayed equation.

Click the formula on the page to edit an exponent. Press Esc to return to the typeset view. If a delimiter is missing, use **Go to line** in the diagnostic. Choose **PDF** at the top to export the result.
