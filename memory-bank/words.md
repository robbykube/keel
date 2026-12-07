# Words we use in the GUI

Assume the reader has not heard NAS jargon. Prefer a plain proposal (Use this / Leave this) over a machine name.

Do not invent clever metaphors. Say what the thing is and what to do.

| We say | Means |
| --- | --- |
| From another computer | Open Keel at this address in a browser on the house network |
| Files | The name a PC uses to open those files. Same name at home and away |
| Disks | Where the files are stored |
| Apps | Programs on this computer. Names and the front door open on their own. Save the name whenever you like, then open an app |
| Away | The same files, when you are not at home |
| Rest | The computer stays on and apps stay closed. Away stays connected |
| Prepare wake | Turn on wake for the built-in network port. The computer stays on. Sleep waits until a Pi on Away can send the wake |
| Sleep when quiet | (Planned.) The EliteDesk may sleep or shut down to save watts. Away on that box pauses until it boots again. A Raspberry Pi stays on Away and can wake it. See wake-and-sleep.md |
| On another computer | Files stay on Proxmox or TrueNAS; keel does not wipe them |
| Disks in this machine | Files would live on drives in the keel box |
| 1 thing to look at | Home’s notice. Sea-glass. Fix it opens Sign in, then Disks. It does not erase |
| in this computer | How much the disks hold. The bar under a disk is how much of it is in use. It starts empty and fills. A long bar is filling up. Red means that disk says it is failing |
| Look around | Check one computer you name. Not a search of every machine |
| Open / closed | Like a computer: the app is on disk; running only when you need it |
| Away | Same files, not on the house Wi‑Fi. The overlay is how you reach them |
| Sign in | A name and password for the page. Until a person is saved, the first sign-in is admin. Settings on the Keel screen can add a person or replace that password. The page records who signed in. A browser on the house network that has signed in once stays signed in, including after a restart. Sign out on that browser forgets it. Away asks again |
| Keyboard on the screen | On the Keel screen, choosing a box that needs letters shows a keyboard. It goes away when you leave the box. A keyboard you plug in still works |
| Download | Save that file to the phone or computer you are using. A folder is opened, not downloaded |
| Try it on one disk | Ask one spinning disk in the USB box to sleep. If it is already asleep, Keel leaves the box to do that |
| Copy this computer | Save the Keel program, the people, and the settings onto the Nightly copy disk, in a folder of their own, apart from the files. A second copy goes on the Third copy disk when that disk is connected |
| Only the house and Away | The page and the folders answer on this network and on Away. The Keel screen still works. Other computers are refused |
| Lock the page | The same page at the Away name, with a lock the browser trusts. The password app asks for that address. The Keel screen stays as it is |
| Video | A call at video and the name you own. Open it on Apps when you want one. Close turns it off. The call also ends when people leave |
| Passwords | The Bitwarden app, at passwords and the name you own. On the phone, paste that address as the server, create the house account, then close new accounts. On the phone, DNS for the house Wi-Fi is this computer. Leave the router's own DNS as it is |
| Papers | Documents filed at papers and the name you own. Open that address on your phone or another computer and create the account for this house. Papers you add are stored in Documents. Files already in Documents stay where they are. On the phone, DNS for the house Wi-Fi is this computer. Leave the router's own DNS as it is |
| Mail | A mailbox on this computer, at mail and the name you own. Open it on your phone or another computer. Sign in as mail with the password Keel shows, then add Gmail or another account. Mail you move here stays here. On the phone, DNS for the house Wi-Fi is this computer. Leave the router's own DNS as it is |
| Devices | Computers that answered on the house network. Look now writes the list. Nothing is blocked |
| Bluetooth | Keyboards and headphones for this computer. Look, then Pair. Disconnect and Forget are on the same page |
| The name you own | The name you bought, such as klaingar.com, saved in Settings. Keel makes each app name, such as photos.klaingar.com, and asks for the lock. You do not type addresses |
| Names | The book of names for this house. Keel opens it on its own. Leave the router DNS as it is |
| Logs | Notes from Names and the front door. Sign in, then open Logs. That works from another computer. While turning on names what failed or ran out of time as the computer started |
| Front door | A small program on this computer. It answers a name you own and sends it to that app. This page stays on its own address |
| Photos | Pictures already in Media. One Open button. Settings picks light or full. Light opens the pictures on Keel's own page. Full starts Immich. Download saves the open picture or video to the phone or computer you are using |
| Watch | Films, shows, and music already in Media. One Open button. The address is watch and the name you own. A small computer is refused it |
| Send to the phone | When something is red, one message goes to the free ntfy app. The phone must be on Away |
| Give it a job | Choose what a disk is for (Files, Nightly copy, …). It erases the disk, after you type its name |
| Open | Start the app if it is closed and show it in the Keel window. Keel signs you in where it can |
| Sign in once | The window asks for an app's name and password one time; Keel keeps them on this computer so Open goes straight in after |
| ? | Press for the why. The page itself says only what to do |
| All good / 1 thing to look at / Needs fixing | The health line above Power, Home's notice and Repair all use these words |
| Use this | Shared folder or files app a person should pick |
| Leave this | Disks for other programs, installer files, or the computer itself |

keel does not invent Proxmox names. After sign-in it reads the names that computer already uses, then applies a few rules (shared folder → Use this; installer disk / program disks → Leave this; a guest named like OpenCloud → family files). This lab needs that list while files stay on rok. Other installs mainly need it once, to keep personal files, then they use a share name.

Machine names (`vm-data`, `local`, `vmbr`, …) stay out of the heading by default. People who already know them can tick “Show the names that computer uses.” Use this / Leave this stays either way.

On the house network, Linux Keel currently uses File Explorer address `\\ip\files`, name `keel`, password `keel`. That is a temporary open LAN default, not a Proxmox password.

Short forms in the GUI (`lsblk`, RSS, …) are dotted links to Guide `#ids`. See terms.js.
