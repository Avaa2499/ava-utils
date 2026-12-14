# encrypter

Encrypts a file so only someone with the key can open it, or decrypts one.

- **Depends on:** file-finder (tier 1).
- **Depended by:** nothing yet.
- **Rules:**
  - It uses an established, audited format and library (e.g. age, OpenPGP or libsodium), never home-made cryptography. The format is chosen when building; whatever it is must refuse a file that has been tampered with.
  - Keys live in the system keyring, or it uses a passphrase the user types. Never a key in a file next to the data.
  - It writes a new file and keeps the original. Permanent removal of the plain copy needs a yes through `file-mover delete`.
  - A lost key means the file is gone for good, and it says so when a key is created.
