# Card page

![Card page](../visuals/card-page.png)

A standalone screen without the shell, rendered inside a centered
[card](card.md):

- **Page container.** Centers the card on the page with
  `flex min-h-screen items-center justify-center p-4`.
- **Card.** Uses `w-full max-w-100 p-12` and stacks, from top to bottom:
  - Heading: centered in `text-3xl` and `font-bold`, with `mb-2` below it.
  - Repository name: centered in `secondary-text`, with `mb-6` below it.
  - Body: the remaining screen content.
