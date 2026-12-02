# file-finder

Lists the files in a folder that match a set of filters.

- **Takes:** a folder, plus filters: name, size, age, empty, broken link, odd permissions, names other systems can't take.
- **Gives:** a list of file paths.
- **Uses:** nothing. It is a source (tier 0).
- **Filters:** only what can be read without opening the file (name, size, dates, entry type, permissions). Anything that needs the contents belongs to another crate (type-detector, broken-file-finder).
