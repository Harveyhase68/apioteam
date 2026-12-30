# User guide

## Install

| System | Package |
|---|---|
| Windows 10 and 11 | `…-setup.exe` installs for your user, without administrator rights. `…-portable.zip` runs from any folder |
| Linux | `.deb`, `.rpm` or `.AppImage`; needs WebKitGTK 4.1 |
| macOS | `.dmg` for Apple silicon (`aarch64`) or Intel (`x64`) |

The packages are not signed yet. Windows shows a SmartScreen warning ("More info", then "Run anyway"); macOS asks you to allow the app
under *System Settings › Privacy & Security*. Compare the file with `SHA256SUMS.txt` if in doubt.

The portable build keeps everything in the folder `data` next to the program. Only the key for your passwords is in the credential store
of the computer. On another computer you therefore enter passwords and tokens again.

## Organize

**Project › Collection › Request** is the only hierarchy. A project is one product or customer, a collection is one API or one part of it.

- Create with **New** or a right click in the tree. Drag to move or sort. **Make a copy** in the menu copies everything inside as well.
- Everything you type is kept at once as a draft (`●`), also if the computer crashes. **Save** makes it the current version.
- `Ctrl+Z` in a request takes back edits, elsewhere it takes back changes to the tree.
- Deleted items stay in the trash for 30 days.

## Send

Enter an address and press `Ctrl+Enter`. The headers that are added automatically are listed below your own ones and can be switched off or
replaced. Every response is kept in the history of its request. Give a response a name to keep it when the history is cleaned.

### Variables

Define variables in a project or collection ("Variables and settings"), and write `{{name}}` anywhere in a request. A collection's variable
wins over one of its project. Point at a variable to see its value.

### Passwords and tokens

Fields for passwords and tokens are encrypted, with a key in the credential store of your computer. Such values are never exported or
synchronized. Mark a variable as secret to treat it the same way. What you type into a normal header or address is **not** encrypted.

## Work together

Click **On this computer** at the top right, then **Connect a repository**.

| Place | Good for |
|---|---|
| GitHub, GitLab | Teams. Every synchronization is one commit |
| Network drive | Teams in one office |
| Dropbox | Your own computers, without the program of Dropbox |
| Folder that OneDrive, Dropbox, Google Drive or iCloud copies | Your own computers, or people who rarely work at the same time |

**GitHub:** create an empty, private repository. Under *Settings › Developer settings › Fine-grained tokens*, create a token for only this
repository with read and write access to *Contents*.

**GitLab:** create an empty, private project, and in it an access token with the role *Developer* and the scope `api`. If the branch is
protected, the role needs permission to push.

**Dropbox:** choose *Sign in and connect* and agree in the browser. ApiOTeam only gets access to the folder `Apps/ApiOTeam`, whose name
can differ with your language. Dropbox does not let you share this folder with others. Sign in with the same account on your other
computers. Until Dropbox has approved the application for everybody, only accounts that the maintainer has enabled can sign in.

Then choose which projects to share. Others connect the same repository and receive them. Changes are exchanged after saving and every few
minutes. `↑` marks what the others do not have yet.

- **Conflicts.** If two people changed the same item, `!` appears. Compare both versions and choose for each field. The version that is not
  used goes to the trash.
- **Passwords** are not shared. Everybody enters their own.
- **Deleted items** remain visible in the history of a Git repository.
- Anybody who can write to the repository can also change where a request is sent. Look at the address before you send your credentials.

## Import, export and backups

**New › Import** reads exports of ApiOTeam, Postman collections (version 2.0 or 2.1) and cURL commands, and shows first what will happen.
**Export** is in the menu of every item. The format is documented, see [Repository format](architecture/04-repository-format.md).

Under **Settings › Backups**, choose a folder for a daily ZIP file. Import it to get something back.

Do not put the database itself into a folder that OneDrive or a similar program copies. Use a repository or a backup for that.

## Shortcuts

All of them can be changed in the settings. On macOS, `Ctrl` is `Cmd`, except for changing tabs.

| Keys | |
|---|---|
| `Ctrl+Enter` | Send |
| `Ctrl+S` | Save |
| `Ctrl+P` | Go to request |
| `Ctrl+N`, `Ctrl+Shift+N`, `Ctrl+Alt+N` | New request, collection, project |
| `Ctrl+Tab`, `Ctrl+Shift+Tab` | Next, previous tab |
| `Ctrl+W`, `Ctrl+Shift+T` | Close tab, reopen it |
| `F2`, `Del` | Rename or delete in the tree |

## Where data is kept

| System | Folder |
|---|---|
| Windows | `%LOCALAPPDATA%\io.github.harveyhase68.apioteam` |
| Linux | `~/.local/share/io.github.harveyhase68.apioteam` |
| macOS | `~/Library/Application Support/io.github.harveyhase68.apioteam` |

Uninstalling keeps this folder. ApiOTeam contacts only the servers you send requests to and the repositories you connect. It has no
telemetry and does not look for updates.
