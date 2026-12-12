//! sudo's and passwd's words, in English or as Arch's German translations give them (sudo.mo, sudoers.mo and
//! Linux-PAM.mo of sudo 1.9.17p2 and Linux-PAM on CachyOS), chosen by LC_ALL, LC_MESSAGES or LANG as gettext does.
//! The few lines BitsOS adds (no password set yet, the assistant without a grant) say plainly what to do.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lang {
    pub de: bool,
}

impl Lang {
    /// gettext's order: the first of LC_ALL, LC_MESSAGES, LANG that is set and not empty.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Lang {
        let v = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| get(k).filter(|v| !v.is_empty()));
        Lang { de: v.is_some_and(|v| v.starts_with("de")) }
    }

    fn t(self, en: &'static str, de: &'static str) -> &'static str {
        if self.de { de } else { en }
    }

    pub fn prompt(self, user: &str) -> String {
        format!("{}{user}: ", self.t("[sudo] password for ", "[sudo] Passwort für "))
    }
    pub fn sorry(self) -> &'static str {
        self.t("Sorry, try again.", "Das hat nicht funktioniert, bitte nochmal probieren.")
    }
    pub fn attempts(self, n: u32) -> String {
        match (self.de, n) {
            (false, 1) => "1 incorrect password attempt".into(),
            (false, n) => format!("{n} incorrect password attempts"),
            (true, 1) => "1 Fehlversuch bei der Passwort-Eingabe".into(),
            (true, n) => format!("{n} Fehlversuche bei der Passwort-Eingabe"),
        }
    }
    pub fn not_in_sudoers(self, user: &str) -> String {
        if self.de { format!("»{user}« ist nicht in der sudoers-Datei.\n") } else { format!("{user} is not in the sudoers file.") }
    }
    pub fn terminal_required(self) -> &'static str {
        self.t(
            "a terminal is required to read the password; either use the -S option to read from standard input or configure an askpass helper",
            "Zum Lesen des Passworts ist ein Terminal erforderlich; verwenden Sie entweder die Option -S, um aus der Standardeingabe zu lesen oder richten Sie das Askpass-Hilfsprogramm ein",
        )
    }
    pub fn password_required(self) -> &'static str {
        self.t("a password is required", "Ein Passwort ist notwendig")
    }
    pub fn timed_out(self) -> &'static str {
        self.t("timed out reading password", "Zeitüberschreitung beim Lesen des Passworts")
    }
    pub fn no_password_given(self) -> &'static str {
        self.t("no password was provided", "Es wurde kein Passwort angegeben")
    }
    pub fn effective_uid(self, path: &str) -> String {
        if self.de {
            format!("Effektive UID ist nicht 0. Liegt {path} auf einem Dateisystem mit gesetzter »nosuid«-Option oder auf einem NFS-Dateisystem ohne Root-Rechte?")
        } else {
            format!("effective uid is not 0, is {path} on a file system with the 'nosuid' option set or an NFS file system without root privileges?")
        }
    }
    /// BitsOS's addition to the line above: the other two ways a set-uid program runs without its owner.
    pub fn effective_uid_why(self) -> &'static str {
        self.t(
            "(on BitsOS also: inside a program's own view (bitsrun, bwrap) or under no_new_privs; sudo works only in a terminal of your own)",
            "(unter BitsOS auch: in der eigenen Sicht eines Programms (bitsrun, bwrap) oder unter no_new_privs; sudo geht nur in einem eigenen Terminal)",
        )
    }
    pub fn command_not_found(self, cmd: &str) -> String {
        format!("{cmd}: {}", self.t("command not found", "Befehl nicht gefunden"))
    }
    pub fn unknown_user(self, user: &str) -> String {
        format!("{}{user}", self.t("unknown user ", "Unbekannter Benutzer "))
    }
    pub fn may_run(self, user: &str, host: &str) -> String {
        if self.de {
            format!("Der Benutzer {user} darf die folgenden Befehle auf {host} ausführen:")
        } else {
            format!("User {user} may run the following commands on {host}:")
        }
    }
    /// pam_faillock's two lines while the tally holds (`left` seconds; its count of failures and the minutes rounded
    /// up), as sudo and passwd both say them before the prompt or the refusal.
    pub fn lock_lines(self, left: i64) -> String {
        format!("{}\n{}", self.locked(crate::faillock::DENY as u32), self.left_to_unlock((left as u64).div_ceil(60)))
    }
    fn locked(self, n: u32) -> String {
        if self.de { format!("Das Konto ist wegen {n} fehlgeschlagener Anmelde-Versuche gesperrt.") } else { format!("The account is locked due to {n} failed logins.") }
    }
    fn left_to_unlock(self, min: u64) -> String {
        match (self.de, min) {
            (false, 1) => "(1 minute left to unlock)".into(),
            (false, m) => format!("({m} minutes left to unlock)"),
            (true, 1) => "(noch 1 Minute zum Entsperren)".into(),
            (true, m) => format!("(noch {m} Minuten zum Entsperren)"),
        }
    }
    /// sudoers' lecture (lecture=once), with its line on the hidden password, shown before a user's first prompt.
    pub fn lecture(self) -> &'static str {
        self.t(
            "\nWe trust you have received the usual lecture from the local System\nAdministrator. It usually boils down to these three things:\n\n    #1) Respect the privacy of others.\n    #2) Think before you type.\n    #3) With great power comes great responsibility.\n\nFor security reasons, the password you type will not be visible.\n\n",
            "\nWir gehen davon aus, dass der lokale Systemadministrator Ihnen die\nRegeln erklärt hat.  Normalerweise läuft es auf drei Regeln hinaus:\n\n    #1) Respektieren Sie die Privatsphäre anderer.\n    #2) Denken Sie nach, bevor Sie tippen.\n    #3) Mit großer Macht kommt große Verantwortung.\n\nDas eingegebene Passwort ist aus Sicherheitsgründen nicht sichtbar.\n\n",
        )
    }
    pub fn no_password_set(self) -> &'static str {
        self.t(
            "no password has been set yet: BitsOS asks for one at its start (on the desktop or the text console)",
            "Es ist noch kein Passwort festgelegt: BitsOS fragt beim Start danach (auf dem Desktop oder an der Textkonsole)",
        )
    }
    pub fn tree_without_grant(self) -> &'static str {
        self.t(
            "the assistant has no sudo right now; Georg grants it for a time at the keyboard (Strg+Alt+G, \"sudo\")",
            "Der Assistent hat gerade kein sudo; Georg erlaubt es für eine Zeit an der Tastatur (Strg+Alt+G, „sudo“)",
        )
    }
    pub fn tree_no_password(self) -> &'static str {
        self.t("the assistant never types the password", "Der Assistent gibt nie das Passwort ein")
    }
    pub fn store_unreadable(self, why: &str) -> String {
        format!("{}: {why}", self.t("the password store cannot be read", "Der Passwortspeicher ist nicht lesbar"))
    }
    // passwd (Linux-PAM's words)
    pub fn changing(self, user: &str) -> String {
        if self.de { format!("Ändern des Passworts für {user}.") } else { format!("Changing password for {user}.") }
    }
    pub fn current(self) -> &'static str {
        self.t("Current password: ", "Geben Sie das aktuelle Passwort ein: ")
    }
    pub fn new_password(self) -> &'static str {
        self.t("New password: ", "Geben Sie ein neues Passwort ein: ")
    }
    pub fn retype(self) -> &'static str {
        self.t("Retype new password: ", "Geben Sie das neue Passwort erneut ein: ")
    }
    pub fn mismatch(self) -> &'static str {
        self.t("Sorry, passwords do not match.", "Die Passwörter stimmen nicht überein.")
    }
    pub fn none_given(self) -> &'static str {
        self.t("No password has been supplied.", "Kein Passwort angegeben.")
    }
    // passwd's closing lines (shadow's lib/pam_pass.c, built with PAM as Arch's) and its refusals.
    pub fn updated(self) -> &'static str {
        self.t("passwd: password updated successfully", "passwd: Passwort erfolgreich geändert")
    }
    pub fn unchanged(self) -> &'static str {
        self.t("passwd: password unchanged", "passwd: Passwort nicht geändert")
    }
    /// pam_strerror(PAM_AUTHTOK_ERR), what passwd says after any refusal of pam_unix.
    pub fn token_error(self) -> &'static str {
        self.t("Authentication token manipulation error", "Fehler beim Ändern des Authentifizierungstoken")
    }
    pub fn no_such_user(self, user: &str) -> String {
        if self.de { format!("passwd: Benutzer »{user}« ist nicht vorhanden") } else { format!("passwd: user '{user}' does not exist") }
    }
    pub fn not_yours(self, user: &str) -> String {
        if self.de {
            format!("passwd: Sie dürfen die Passwortinformationen für {user} nicht anzeigen oder ändern.")
        } else {
            format!("passwd: You may not view or modify password information for {user}.")
        }
    }
}

impl Lang {
    pub fn not_executable(self, cmd: &str) -> String {
        if self.de { format!("{cmd} konnte nicht ausgeführt werden") } else { format!("unable to execute {cmd}") }
    }
    pub fn owned_wrong(self, path: &str, uid: u32) -> String {
        if self.de { format!("{path} gehört UID {uid}, sollte UID 0 gehören") } else { format!("{path} is owned by uid {uid}, should be 0") }
    }
    pub fn world_writable(self, path: &str) -> String {
        if self.de { format!("{path} ist für alle beschreibbar (world writable)") } else { format!("{path} is world writable") }
    }
    pub fn parse_error(self, path: &str, line: usize) -> String {
        if self.de { format!("Syntaxfehler in {path} nahe Zeile {line}") } else { format!("parse error in {path} near line {line}") }
    }
    pub fn no_sources(self) -> &'static str {
        self.t("no valid sudoers sources found, quitting", "Keine gültige sudoers-Quelle gefunden, Programmende")
    }
}
