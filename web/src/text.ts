// SPDX-License-Identifier: AGPL-3.0-or-later
// Every sentence the page shows, in English and in Czech. The recovery
// words themselves are English in both: they come from one pinned list.
//
// What the recovery engine or the server says when something fails is
// shown as it comes, in English, after a sentence in the page's language.

const en = {
  product: "Bakkit recovery",
  nav: {
    label: "Sections",
    files: "Files",
    history: "History",
    pending: "Pending deletion",
    exports: "Exports",
    account: "Account",
    lock: "Lock",
    reload: "Read again",
  },
  license: "Bakkit is free software under the GNU AGPL, version 3 or later.",
  sourceCode: "Source code",
  engineLoaded: (format: number, api: number) => `Recovery engine loaded: repository format ${format}, API ${api}.`,
  engineFailed: (reason: string) => `The recovery engine could not start: ${reason}`,
  kdfTook: (ms: number) => `Unlocking with recovery words takes about ${ms} ms on this device.`,

  unlockTitle: "Recover your backups",
  serverIs: "Server: ",
  alias: "Account name",
  aliasHint: "Leave it empty when the server has one account without a name.",
  busyReading: "Another file is being read. Try again when it is done.",
  busyExporting: "An export is running. Wait until it has finished, or cancel it, and try again.",
  words: "Recovery words",
  wordsHint:
    "The words stay in this browser. Keys are derived and files are decrypted here; the server gets neither the words nor the keys. " +
    "They are kept in memory only, until you lock or close this page. " +
    "This page is delivered by the server above: use it on a device and with a server you trust.",
  unlock: "Unlock",
  unlocking: "Deriving the keys from the words. This takes a few seconds.",
  readingList: "Reading the list of backups.",
  unlockFailed: (reason: string) => `Could not unlock: ${reason}`,
  lockedByYou: "Locked. The keys are gone from this page.",
  lockedIdle: (seconds: number) =>
    `Locked after ${seconds < 120 ? `${seconds} seconds` : `${Math.round(seconds / 60)} minutes`} without activity. The keys are gone from this page.`,
  reloadFailed: (reason: string) => `The list could not be read again: ${reason}`,

  closureBanner: (time: string) =>
    `This account is being closed. The server removes all of its data no earlier than ${time}. Until then you can export everything and cancel the closure.`,
  removalSuspended: "The server has paused all removal until its administrator confirms its clock. Deadlines pass without effect meanwhile.",

  filesTitle: "Files as they are now",
  noFiles: "No file is backed up in this account now. Deleted files and older versions are under History.",
  selectAll: "Select all",
  clearSelection: "Clear selection",
  selectedCount: (count: number) => (count === 1 ? "1 selected" : `${count} selected`),
  exportSelected: "Export selected",
  download: "Download",
  preview: "Preview",
  previewTooLarge: (limit: string) => `Only files of up to ${limit} can be previewed. Download this one.`,
  previewCut: (limit: string) => `This is the first ${limit} of the file.`,
  noPreview: "There is no preview for this kind of file. Text and common pictures can be previewed; download this one.",
  selectFolder: (name: string) => `Select everything in ${name}`,
  showHistory: "History",
  linkTo: (target: string) => `link to ${target}`,
  downloading: (name: string) => `Downloading and decrypting ${name}.`,
  downloaded: (name: string) => `${name} was decrypted, checked and handed to the browser as a download.`,
  downloadFailed: (name: string, reason: string) => `${name} could not be downloaded: ${reason}`,
  tooLarge: (limit: string) => `This file is larger than ${limit}. Export it as an archive instead.`,
  recordMismatch: (name: string) =>
    `${name} was decrypted whole, but what the server lists for this version is not what the device that backed it up signed. Treat the server with suspicion.`,
  unreadable: (count: number) =>
    count === 1 ? "The record of 1 file cannot be read. It is listed under History." : `The records of ${count} files cannot be read. They are listed under History.`,

  historyTitle: "History",
  historyIntro: "Every file the server still has a version of, deleted ones included.",
  filter: "Show files whose path contains",
  deletedTag: "deleted",
  unreadableTag: "record cannot be read",
  versionsCount: (count: number) => (count === 1 ? "1 version" : `${count} versions`),
  showMore: (left: number) => `Show more (${left} left)`,
  noMatch: "No file matches.",
  colSelect: "Select",
  colReceived: "Backed up",
  colVersion: "Version",
  colSize: "Size",
  colState: "State",
  stateKept: "kept",
  statePending: (time: string) => `waiting for removal, no earlier than ${time}`,
  stateHeld: "held back from removal",
  stateBeingRemoved: "being removed, cannot be read any more",
  deletedRecord: "deleted on the device",
  unreadableRecord: "this record cannot be read",
  currentTag: "current",
  unknownPath: "(path unknown)",

  pendingTitle: "Pending deletion",
  pendingIntro: (days: number) =>
    `Versions the server is going to remove, and versions held back from removal. A version waits at least ${days} days before it is removed. Once removed, it cannot be recovered.`,
  noPending: "Nothing is waiting for removal.",
  keep: "Keep this version",
  letGo: "End the hold",
  removalAt: (time: string) => `removed no earlier than ${time}`,
  reasons: {
    retention: "older than the history the server keeps",
    source_deleted: "the file was deleted on the device",
    requested: "removal was asked for",
    released: "its hold was ended",
  } as Record<string, string>,
  keepTitle: "Keep this version",
  keepBody: (path: string) => `"${path}" is taken out of removal and held until you end the hold.`,
  letGoTitle: "End the hold",
  letGoBody: (path: string) =>
    `"${path}" is no longer held. It becomes normal history when the server's rules keep it, and starts a new full waiting period otherwise.`,
  keptDone: "The version is held back from removal.",
  letGoDone: "The hold is ended.",
  closureFirstTitle: "Cancel the account closure first",
  closureFirstBody:
    "This account is being closed, and a closing account removes all versions together. Keeping one version changes nothing until the closure is cancelled.",

  wordsAgain: "Recovery words",
  wordsAgainHint: "A change to the account takes the recovery words again. They are used for this one request and not kept.",
  cancel: "Cancel",
  close: "Close",
  working: "Working. This takes a few seconds.",
  failed: (reason: string) => `It did not go through: ${reason}`,

  exportsTitle: "Exports",
  what: "What to export",
  whatSelected: (count: number) => `The files and versions selected under Files and History (${count})`,
  whatCurrent: "Every file as it is now",
  whatHistory: "All history that can still be recovered: kept versions, versions waiting for removal and held versions",
  goneNote: "Versions the server has already removed cannot be recovered or exported.",
  how: "How to save it",
  howStream: "Straight into one file",
  howStreamHint: "One ZIP archive of any size, written to the place you choose while it is decrypted.",
  howArchives: (limit: string) => `Several archives of at most ${limit}`,
  howArchivesHint:
    "Each archive is whole by itself and is saved as a normal download. A file larger than the limit gets an archive of its own, which this browser has to hold whole before it can save it.",
  noStream:
    "This browser cannot write a file while it is being made. The whole account can still be exported here as several archives. A Chromium-based desktop browser or the Bakkit desktop program writes one file of any size.",
  tested: "Tested with Chrome: an export of 5 GiB, one file of more than 4 GiB in it, written straight into a file; and archives of up to 300 MiB as downloads.",
  prepare: "Work out the export",
  preparing: "Working out the export.",
  planSummary: (files: number, size: string, archives: number) =>
    `${files} ${files === 1 ? "file" : "files"}, ${size}, in ${archives} ${archives === 1 ? "archive" : "archives"}.`,
  planEmpty: "There is nothing to export in this choice.",
  leftOut: (count: number) =>
    `${count} ${count === 1 ? "version" : "versions"} asked for cannot be exported (a record that cannot be read, or the server is removing it). The index names each.`,
  archiveRow: (number: number, of: number, files: number, size: string) =>
    `Archive ${number} of ${of}: ${files} ${files === 1 ? "file" : "files"}, ${size}`,
  fromTo: (first: string, last: string) => `from ${first} to ${last}`,
  save: "Save",
  saveAgain: "Save again",
  chooseAndStart: "Choose where to save and start",
  saveIndex: "Save the list of all archives",
  runningStatus: (items: number, of: number, written: string) => `${items} of ${of} files, ${written} written`,
  cancelExport: "Cancel",
  cancelling: "Stopping.",
  statusTodo: "not saved yet",
  statusSaved: (files: number, size: string) =>
    `Saved: ${files} ${files === 1 ? "file" : "files"}, ${size}, each checked while it was decrypted.`,
  statusDurable:
    "The browser took the archive over. That does not prove it is safely on your disk: open it, or check it against its index, before you rely on it.",
  statusProblems: "NOT complete. The archive was saved with what could be read; its index says what is missing.",
  statusCancelledBlob: "Cancelled. Nothing was saved.",
  statusCancelledStream: "Cancelled. The file you chose holds an archive that says it is incomplete; delete it.",
  statusFailed: (reason: string) => `Failed, nothing usable was saved: ${reason}`,
  failuresHead: "Not exported whole:",
  mismatchHead: "Exported whole, but the server's record of these is not what the backing-up device signed:",
  stoppedBecause: (reason: string) => `The export ended early: ${reason}`,
  unprotected:
    "The server gave no read lease for the whole export, so a version whose removal came due meanwhile may be missing.",
  continueNote:
    "The archives are numbered the same way each time as long as the account does not change in between: nothing new is backed up and the server removes no older version. Then you can come back later, unlock and go on with the next number. If the next archive does not begin with the file your saved list gives for it, start again with number 1.",
  exportDoesNotClose: "Exporting changes nothing on the server. It does not close the account.",

  accountTitle: "Account",
  accountName: "Account name",
  accountId: "Account ID",
  server: "Server",
  stateLabel: "State",
  states: {
    active: "active",
    closure_pending: "closure pending",
    purging: "being removed",
    closed: "closed",
    unclaimed: "not set up",
  } as Record<string, string>,
  storedLabel: "Stored",
  stored: (stored: string, quota: string | null) => (quota === null ? `${stored}, no limit` : `${stored} of ${quota}`),
  versionsLabel: "Versions",
  counts: (kept: number, pending: number, held: number) => `${kept} kept, ${pending} waiting for removal, ${held} held`,
  protectionLabel: "Waiting period before removal",
  days: (days: number) => (days === 1 ? "1 day" : `${days} days`),
  closeTitle: "Close the account",
  closeIntro:
    "Closing stops new backups at once and, after the server's waiting period, removes everything this account holds on this server. " +
    "Export what you want to keep first. Exporting and closing are separate: neither does the other.",
  exportFirst: "Export backups",
  closeAccount: "Close the account",
  closeDialogTitle: "Close this account",
  closeIdentity: (alias: string, server: string) => (alias === "" ? `The account on ${server}` : `Account "${alias}" on ${server}`),
  closeConsequences: [
    "New backups stop at once, on every device.",
    "All remaining history is removed, held versions included.",
    "Until removal begins you can still unlock, export everything and cancel the closure, from any browser, with the recovery words alone.",
    "Once removal has begun, nothing can be recovered.",
  ],
  closeEarliest: (time: string, days: number) =>
    `The server waits ${days === 1 ? "1 day" : `${days} days`}: nothing is removed before ${time}. Asking again does not shorten the wait.`,
  closeAck: "I understand that all backups of this account will be removed.",
  scheduleClosure: "Schedule the account closure",
  closureScheduled: (time: string) => `The account closure is scheduled. Nothing is removed before ${time}.`,
  closingTitle: "The account closure is pending",
  closingBody: (scheduled: string, time: string) =>
    `Scheduled ${scheduled}. The server removes everything no earlier than ${time}. New backups are blocked.`,
  cancelClosure: "Cancel the account closure",
  cancelClosureTitle: "Cancel the account closure",
  cancelClosureBody: "The account becomes active again and nothing is removed because of the closure.",
  closureCancelled: "Account closure cancelled. Existing backups are available.",
  reauthorize:
    "Devices whose access was ended by the closure have to be authorized again before they back up. Versions that were waiting for removal keep their own deadlines.",
  eventsTitle: "What happened to the data",
  noEvents: "Nothing yet.",
  events: {
    versions_scheduled: "versions put up for removal",
    removal_requested: "removal of a version asked for",
    version_recalled: "version held back from removal",
    hold_released: "hold ended",
    versions_restored: "versions back in normal history",
    versions_purging: "removal of versions began",
    versions_collected: "versions removed",
    closure_scheduled: "account closure scheduled",
    closure_cancelled: "account closure cancelled",
  } as Record<string, string>,
};

const cs: typeof en = {
  product: "Bakkit: obnova",
  nav: {
    label: "Oddíly",
    files: "Soubory",
    history: "Historie",
    pending: "Čeká na smazání",
    exports: "Exporty",
    account: "Účet",
    lock: "Zamknout",
    reload: "Načíst znovu",
  },
  license: "Bakkit je svobodný software pod licencí GNU AGPL verze 3 nebo novější.",
  sourceCode: "Zdrojový kód",
  engineLoaded: (format, api) => `Jádro obnovy načteno: formát úložiště ${format}, API ${api}.`,
  engineFailed: (reason) => `Jádro obnovy se nepodařilo spustit: ${reason}`,
  kdfTook: (ms) => `Odemčení obnovovacími slovy trvá na tomto zařízení asi ${ms} ms.`,

  unlockTitle: "Obnova záloh",
  serverIs: "Server: ",
  alias: "Název účtu",
  aliasHint: "Nechte prázdné, pokud má server jediný účet bez názvu.",
  busyReading: "Právě se čte jiný soubor. Zkuste to znovu, až bude hotovo.",
  busyExporting: "Probíhá export. Počkejte, až skončí, nebo ho přerušte, a zkuste to znovu.",
  words: "Obnovovací slova",
  wordsHint:
    "Slova zůstávají v tomto prohlížeči. Klíče se odvozují a soubory dešifrují tady; server nedostane slova ani klíče. " +
    "Drží se jen v paměti, dokud stránku nezamknete nebo nezavřete. " +
    "Tuto stránku dodává server uvedený výše: používejte ji na zařízení a se serverem, kterým věříte.",
  unlock: "Odemknout",
  unlocking: "Odvozuji klíče ze slov. Trvá to několik sekund.",
  readingList: "Načítám seznam záloh.",
  unlockFailed: (reason) => `Odemknout se nepodařilo: ${reason}`,
  lockedByYou: "Zamčeno. Klíče už na této stránce nejsou.",
  lockedIdle: (seconds) =>
    `Zamčeno po ${seconds < 120 ? `${seconds} sekundách` : `${Math.round(seconds / 60)} minutách`} nečinnosti. Klíče už na této stránce nejsou.`,
  reloadFailed: (reason) => `Seznam se nepodařilo načíst znovu: ${reason}`,

  closureBanner: (time) =>
    `Tento účet se ruší. Server smaže všechna jeho data nejdříve ${time}. Do té doby můžete vše exportovat a zrušení účtu odvolat.`,
  removalSuspended: "Server pozastavil veškeré mazání, dokud jeho správce nepotvrdí hodiny serveru. Lhůty zatím plynou bez účinku.",

  filesTitle: "Soubory v současném stavu",
  noFiles: "V tomto účtu teď není zálohovaný žádný soubor. Smazané soubory a starší verze jsou v Historii.",
  selectAll: "Vybrat vše",
  clearSelection: "Zrušit výběr",
  selectedCount: (count) => `Vybráno: ${count}`,
  exportSelected: "Exportovat vybrané",
  download: "Stáhnout",
  preview: "Náhled",
  previewTooLarge: (limit) => `Náhled je jen pro soubory do ${limit}. Tento si stáhněte.`,
  previewCut: (limit) => `Toto je prvních ${limit} souboru.`,
  noPreview: "Pro tento druh souboru náhled není. Náhled mají texty a běžné obrázky; tento soubor si stáhněte.",
  selectFolder: (name) => `Vybrat vše ve složce ${name}`,
  showHistory: "Historie",
  linkTo: (target) => `odkaz na ${target}`,
  downloading: (name) => `Stahuji a dešifruji ${name}.`,
  downloaded: (name) => `Soubor ${name} je dešifrován, zkontrolován a předán prohlížeči ke stažení.`,
  downloadFailed: (name, reason) => `Soubor ${name} se nepodařilo stáhnout: ${reason}`,
  tooLarge: (limit) => `Tento soubor je větší než ${limit}. Exportujte ho raději jako archiv.`,
  recordMismatch: (name) =>
    `Soubor ${name} je dešifrován celý, ale to, co server k této verzi eviduje, neodpovídá tomu, co podepsalo zálohující zařízení. Berte server s nedůvěrou.`,
  unreadable: (count) =>
    count === 1 ? "Záznam 1 souboru nelze přečíst. Najdete ho v Historii." : `Záznamy ${count} souborů nelze přečíst. Najdete je v Historii.`,

  historyTitle: "Historie",
  historyIntro: "Všechny soubory, od kterých má server ještě nějakou verzi, včetně smazaných.",
  filter: "Zobrazit soubory, jejichž cesta obsahuje",
  deletedTag: "smazáno",
  unreadableTag: "záznam nelze přečíst",
  versionsCount: (count) => `verzí: ${count}`,
  showMore: (left) => `Zobrazit další (zbývá ${left})`,
  noMatch: "Žádný soubor neodpovídá.",
  colSelect: "Vybrat",
  colReceived: "Zálohováno",
  colVersion: "Verze",
  colSize: "Velikost",
  colState: "Stav",
  stateKept: "uchováno",
  statePending: (time) => `čeká na smazání, nejdříve ${time}`,
  stateHeld: "zadrženo před smazáním",
  stateBeingRemoved: "maže se, už nejde přečíst",
  deletedRecord: "na zařízení smazáno",
  unreadableRecord: "tento záznam nelze přečíst",
  currentTag: "aktuální",
  unknownPath: "(cesta není známa)",

  pendingTitle: "Čeká na smazání",
  pendingIntro: (days) =>
    `Verze, které se server chystá smazat, a verze zadržené před smazáním. Verze čeká před smazáním nejméně ${days} dní. Po smazání ji už nelze obnovit.`,
  noPending: "Na smazání nic nečeká.",
  keep: "Ponechat tuto verzi",
  letGo: "Ukončit zadržení",
  removalAt: (time) => `smazání nejdříve ${time}`,
  reasons: {
    retention: "starší než historie, kterou server uchovává",
    source_deleted: "soubor byl na zařízení smazán",
    requested: "o smazání bylo požádáno",
    released: "její zadržení bylo ukončeno",
  },
  keepTitle: "Ponechat tuto verzi",
  keepBody: (path) => `Verze „${path}“ bude vyňata z mazání a zadržena, dokud zadržení neukončíte.`,
  letGoTitle: "Ukončit zadržení",
  letGoBody: (path) =>
    `Verze „${path}“ už nebude zadržena. Pokud ji pravidla serveru uchovávají, stane se běžnou historií; jinak jí začne nová celá čekací lhůta.`,
  keptDone: "Verze je zadržena před smazáním.",
  letGoDone: "Zadržení je ukončeno.",
  closureFirstTitle: "Nejdřív odvolejte zrušení účtu",
  closureFirstBody:
    "Tento účet se ruší a rušený účet maže všechny verze najednou. Ponechání jedné verze nic nezmění, dokud zrušení účtu neodvoláte.",

  wordsAgain: "Obnovovací slova",
  wordsAgainHint: "Změna účtu vyžaduje obnovovací slova znovu. Použijí se jen pro tento jeden požadavek a neukládají se.",
  cancel: "Zpět",
  close: "Zavřít",
  working: "Pracuji. Trvá to několik sekund.",
  failed: (reason) => `Nepodařilo se: ${reason}`,

  exportsTitle: "Exporty",
  what: "Co exportovat",
  whatSelected: (count) => `Soubory a verze vybrané v Souborech a Historii (${count})`,
  whatCurrent: "Všechny soubory v současném stavu",
  whatHistory: "Celou historii, kterou lze ještě obnovit: uchované verze, verze čekající na smazání a zadržené verze",
  goneNote: "Verze, které server už smazal, nelze obnovit ani exportovat.",
  how: "Jak uložit",
  howStream: "Rovnou do jednoho souboru",
  howStreamHint: "Jeden archiv ZIP libovolné velikosti, zapisovaný na vámi zvolené místo už během dešifrování.",
  howArchives: (limit) => `Několik archivů po nejvýše ${limit}`,
  howArchivesHint:
    "Každý archiv je úplný sám o sobě a uloží se jako běžné stahování. Soubor větší než limit dostane vlastní archiv, který musí prohlížeč před uložením držet celý.",
  noStream:
    "Tento prohlížeč neumí zapisovat soubor průběžně. Celý účet tu přesto lze exportovat jako několik archivů. Jeden soubor libovolné velikosti zapíše počítačový prohlížeč založený na Chromiu nebo program Bakkit.",
  tested: "Vyzkoušeno v Chrome: export 5 GiB, v něm jeden soubor větší než 4 GiB, zapsaný rovnou do souboru; a archivy do 300 MiB jako stahování.",
  prepare: "Připravit export",
  preparing: "Připravuji export.",
  planSummary: (files, size, archives) => `Souborů: ${files}, ${size}, archivů: ${archives}.`,
  planEmpty: "V této volbě není co exportovat.",
  leftOut: (count) =>
    `Požadovaných verzí, které nelze exportovat: ${count} (záznam nelze přečíst, nebo je server už maže). Seznam je uvádí jmenovitě.`,
  archiveRow: (number, of, files, size) => `Archiv ${number} z ${of}: souborů ${files}, ${size}`,
  fromTo: (first, last) => `od ${first} po ${last}`,
  save: "Uložit",
  saveAgain: "Uložit znovu",
  chooseAndStart: "Zvolit místo uložení a začít",
  saveIndex: "Uložit seznam všech archivů",
  runningStatus: (items, of, written) => `${items} z ${of} souborů, zapsáno ${written}`,
  cancelExport: "Přerušit",
  cancelling: "Zastavuji.",
  statusTodo: "zatím neuloženo",
  statusSaved: (files, size) => `Uloženo: souborů ${files}, ${size}, každý zkontrolován při dešifrování.`,
  statusDurable:
    "Prohlížeč archiv převzal. To nedokazuje, že je bezpečně na disku: než se na něj spolehnete, otevřete ho nebo ho porovnejte s jeho seznamem.",
  statusProblems: "NENÍ úplný. Archiv byl uložen s tím, co šlo přečíst; jeho seznam uvádí, co chybí.",
  statusCancelledBlob: "Přerušeno. Nic se neuložilo.",
  statusCancelledStream: "Přerušeno. Zvolený soubor obsahuje archiv, který o sobě uvádí, že není úplný; smažte ho.",
  statusFailed: (reason) => `Selhalo, nic použitelného se neuložilo: ${reason}`,
  failuresHead: "Neexportováno celé:",
  mismatchHead: "Exportováno celé, ale záznam serveru o nich neodpovídá tomu, co podepsalo zálohující zařízení:",
  stoppedBecause: (reason) => `Export skončil předčasně: ${reason}`,
  unprotected:
    "Server neposkytl zámek čtení na celou dobu exportu, takže verze, jejíž smazání mezitím nastalo, může chybět.",
  continueNote:
    "Archivy se číslují pokaždé stejně, dokud se účet mezitím nezmění: nezálohuje se nic nového a server neodstraní žádnou starší verzi. Pak se můžete vrátit později, odemknout a pokračovat dalším číslem. Pokud další archiv nezačíná souborem, který pro něj uvádí uložený seznam, začněte znovu číslem 1.",
  exportDoesNotClose: "Export na serveru nic nemění. Účet neruší.",

  accountTitle: "Účet",
  accountName: "Název účtu",
  accountId: "ID účtu",
  server: "Server",
  stateLabel: "Stav",
  states: {
    active: "aktivní",
    closure_pending: "čeká na zrušení",
    purging: "maže se",
    closed: "zrušen",
    unclaimed: "nenastaven",
  },
  storedLabel: "Uloženo",
  stored: (stored, quota) => (quota === null ? `${stored}, bez limitu` : `${stored} z ${quota}`),
  versionsLabel: "Verze",
  counts: (kept, pending, held) => `uchováno ${kept}, čeká na smazání ${pending}, zadrženo ${held}`,
  protectionLabel: "Čekací lhůta před smazáním",
  days: (days) => `${days} dní`,
  closeTitle: "Zrušení účtu",
  closeIntro:
    "Zrušení okamžitě zastaví nové zálohy a po čekací lhůtě serveru smaže vše, co tento účet na serveru má. " +
    "Nejdřív si exportujte, co chcete zachovat. Export a zrušení jsou oddělené: jedno neudělá druhé.",
  exportFirst: "Exportovat zálohy",
  closeAccount: "Zrušit účet",
  closeDialogTitle: "Zrušit tento účet",
  closeIdentity: (alias, server) => (alias === "" ? `Účet na serveru ${server}` : `Účet „${alias}“ na serveru ${server}`),
  closeConsequences: [
    "Nové zálohy se okamžitě zastaví, na všech zařízeních.",
    "Smaže se celá zbývající historie včetně zadržených verzí.",
    "Dokud mazání nezačne, můžete dál odemknout, vše exportovat a zrušení odvolat, z libovolného prohlížeče a jen s obnovovacími slovy.",
    "Jakmile mazání začne, nic už obnovit nelze.",
  ],
  closeEarliest: (time, days) =>
    `Server čeká ${days} dní: před ${time} se nic nesmaže. Opakovaná žádost lhůtu nezkrátí.`,
  closeAck: "Rozumím, že všechny zálohy tohoto účtu budou smazány.",
  scheduleClosure: "Naplánovat zrušení účtu",
  closureScheduled: (time) => `Zrušení účtu je naplánováno. Před ${time} se nic nesmaže.`,
  closingTitle: "Účet čeká na zrušení",
  closingBody: (scheduled, time) =>
    `Naplánováno ${scheduled}. Server vše smaže nejdříve ${time}. Nové zálohy jsou zablokované.`,
  cancelClosure: "Odvolat zrušení účtu",
  cancelClosureTitle: "Odvolat zrušení účtu",
  cancelClosureBody: "Účet bude znovu aktivní a kvůli zrušení se nic nesmaže.",
  closureCancelled: "Zrušení účtu bylo odvoláno. Stávající zálohy jsou k dispozici.",
  reauthorize:
    "Zařízení, kterým zrušení ukončilo přístup, je před dalším zálohováním potřeba znovu autorizovat. Verze, které čekaly na smazání, si ponechávají své lhůty.",
  eventsTitle: "Co se s daty dělo",
  noEvents: "Zatím nic.",
  events: {
    versions_scheduled: "verze určeny ke smazání",
    removal_requested: "požádáno o smazání verze",
    version_recalled: "verze zadržena před smazáním",
    hold_released: "zadržení ukončeno",
    versions_restored: "verze zpět v běžné historii",
    versions_purging: "začalo mazání verzí",
    versions_collected: "verze smazány",
    closure_scheduled: "zrušení účtu naplánováno",
    closure_cancelled: "zrušení účtu odvoláno",
  },
};

// `?lang=` is for somebody whose browser speaks another language than
// they want here; no setting is stored.
function chosen(): "en" | "cs" {
  const asked = new URLSearchParams(location.search).get("lang");
  if (asked === "en" || asked === "cs") return asked;
  return navigator.language.toLowerCase().startsWith("cs") ? "cs" : "en";
}

export const lang = chosen();
export const t = lang === "cs" ? cs : en;
