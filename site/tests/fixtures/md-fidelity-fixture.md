---
title: Fidelity fixture
status: draft
---

# Fidelity Fixture

## Tables and inline

| Left | Center | Right |
|:-----|:------:|------:|
| `code` | **bold** | ~~strike~~ |

Autolink https://example.com and <kbd>Ctrl</kbd>+<kbd>C</kbd>, H<sub>2</sub>O, x<sup>2</sup>.

## Task list

- [x] done
- [ ] todo

## Alerts

> [!WARNING]
> Careful now.

## Footnotes

Claim with a note.[^1]

[^1]: The note.

## Code

```python
def f(x: int) -> int:
    return x * 2
```

## Mermaid

```mermaid
flowchart LR
  A[Fetch] --> B[Parse] --> C[Sanitize]
```

## Math

Inline $E = mc^2$ and block:

$$
\int_0^1 x^2\,dx = \tfrac13
$$

## Raw HTML

<details><summary>More</summary>

Hidden **content**.

</details>

<img src="img/dot.svg" width="20" alt="dot">

<script>window.PWNED = 1</script>
<a href="javascript:alert(1)">bad</a>
<img src=x onerror="window.PWNED=2">

## Links

[Guide](guide/intro.md#step-two), [source](../src/main.rs), [section](#tables-and-inline).
