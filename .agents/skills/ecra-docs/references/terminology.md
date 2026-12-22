# Terminology and wording

Use the terms the project and the code already use, and make unfamiliar concepts
clear to the intended reader. Consistent terminology lets a reader connect the
documentation to declarations, error values, types, and surrounding design
decisions without guessing synonyms.

## Use the code’s terminology

Use standard technical terms and the names used consistently by the code. For
kernel image sections, use section. For a physical memory region table, region
is appropriate. Preserve distinctions between concepts with different technical
meanings; do not vary a concept’s name just for wording. Use a synonym only when
it names a distinct concept or makes an established distinction clearer.

Use ordinary, concrete wording for actions and relationships. Prefer the actual
lock, field, mapping or caller to an unexplained abstraction. Explain unfamiliar
specialized terms or abbreviations for the intended audience. If a necessary
project-specific concept has no suitable established term, ask the user before
introducing and defining a new one.

## Use consistent grammatical forms

- Use third-person singular present-tense verb phrases for function summaries.
- Use noun phrases for types and constants.
- Use content or role descriptions for modules.
- Enum variants can use noun phrases or sentences.
- Impl summaries can use verb or noun phrases.

Match a standalone document’s existing language and terminology. Use standard
technical terms consistently across the document and the documentation it links
to.
