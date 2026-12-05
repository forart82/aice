# Fix Slug Truncation Off-by-One Bug

Run `python3 -m unittest discover -s tests` to reproduce the failing test in `src/slug.py`, fix the off-by-one max-length bug so `slugify(text, max_len)` never exceeds `max_len` characters and never ends with a trailing hyphen after truncation, and verify all tests pass.
