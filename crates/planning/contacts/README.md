# contacts

Reads and changes a local vCard file. New cards use UTF-8 vCard 4.0 with escaped and folded text.

- `list` and `find ""` list all readable cards. `find <text>` uses a case-insensitive substring for names and emails, including any spaces you give. For phones, it keeps only ASCII digits in both values. At least three query digits must match in a row. The stored phone keeps its format.
- `add <name> [--email <email>]... [--phone <phone>]...` gives each card a new UID, even for identical cards. Names, emails and phones cannot be blank or contain NUL or a carriage return.
- `change <uid> [--name <name>] [--email <email>]... [--phone <phone>]...` replaces only the fields you give. If you give emails or phones, that list replaces all old values of that field. The next search reads the updated card.
- `delete <uid>` needs approval in the terminal or GUI. A missing or shared UID gives an error for change and delete.

## Design rules

- **Depends on:** nothing (tier 0).
- **Depended by:** nothing.

## Sample reply

Replies have `outcome` and `problems`. The outcome is `Found` for list and find, or `Added`, `Changed` or `Deleted` for writes. Copy the UID from the returned card to change or delete it.

`au contacts add Ada --email ada@example.test`

```json
{
  "outcome": {
    "Added": {
      "uid": "urn:x-ava-utils:18f139e942b5a57c-cbcaaa88dadf5849@ava-utils",
      "name": "Ada",
      "emails": ["ada@example.test"],
      "phones": []
    }
  },
  "problems": []
}
```
