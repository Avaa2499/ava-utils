# encryptor

Encrypts a file so only someone with the key can open it, or decrypts one.

- **Depends on:** file-finder (tier 1).
- **Depended by:** nothing yet.
- **Predicted usefulness:** 5/10. Encrypted backups to an untrusted drive or cloud, sending a sensitive file, keeping documents locked.
- **Rules:**
  - It uses an established, audited format and library (e.g. age, OpenPGP or libsodium), never home-made cryptography. The format is chosen when building; whatever it is must refuse a file that has been tampered with.
  - Keys live in the system keyring, or it uses a passphrase the user types. Never a key in a file next to the data.
  - It writes a new file and never deletes the original; removing the plain copy goes through file-mover with the user's yes.
  - A lost key means the file is gone for good, and it says so when a key is created.
