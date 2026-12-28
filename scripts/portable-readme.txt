Calltrix Portable for Windows x64 (alpha)

Extract the entire Calltrix-Portable folder to a trusted, writable NTFS
location. Run Calltrix.exe from that folder. Microsoft Edge WebView2 Runtime
must be available on the computer.

The first launch creates data/ beside Calltrix.exe. This profile is separate
from an installed copy. It includes settings, accounts, contacts, call history,
messages and notes. These files are unencrypted. Keep the folder and any
backups private and protect removable drives with encryption.

Windows stores SIP passwords separately for your user. Be prepared to enter
them again after moving to another PC or Windows account.

Use a fresh test profile for this alpha. Older account files and private
account-recovery-* folders in data/ may contain passwords. Protect the
originals and any copies. Never include these files in support reports.
If accounts are locked, close the app and retry with the original Windows
user and credential vault. If verification fails, use a fresh profile.

Keep data/portable.id with the profile. Copies with the same ID share a
credential namespace on the same Windows account. Use one copy at a time.
NTFS permissions can prevent another user from opening the original drive.
To transfer to a different Windows account, close the app as the original
user and transfer a private copy of the entire folder using secure storage.
Extract it into a private folder owned by the destination user without
preserving the old NTFS permissions. Do not grant everyone access.

Close Calltrix completely before copying the folder or removing the drive.
Wait for WebView2 to finish closing. If Windows reports that files are
still in use, wait a few seconds and retry. Eject removable drives safely.
To update, back up the whole folder, then replace the application files
with those from the new portable archive. Keep the existing data/ folder.

Use a trusted test network and avoid sensitive calls, messages and PINs.
New accounts default to UDP + RTP on port 5060. UDP, TCP and UDP + TCP
leave calls and messages unencrypted. Mixed mode needs both transports
on the same server port. Existing accounts keep their settings.

Choose TLS + SRTP on port 5061 if supported. Enter the server name on the
certificate. Windows must trust its issuer and the server must support
SDES-SRTP. Your provider can access the audio. TLS only leaves audio
unencrypted. Calltrix never falls back from TLS to a plain connection.
Check the security label on the connected call.

Avoid sharing a data folder with v0.1.0. Saving account edits in the older
version can drop the mixed-mode setting. Reselect UDP + TCP in the newer
version and re-enter the password if prompted. If the account has stored
messages, create a separate account to change transports.
