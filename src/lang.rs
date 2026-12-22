//! Polish interface texts. English texts are the keys, so code stays readable.
use std::{borrow::Cow, collections::HashMap, fmt::Display, sync::LazyLock, sync::OnceLock};

/// Translates a text and fills in its `{}` places. A translation can also use
/// `{0}`, `{1}` and so on to change their order or leave one out.
macro_rules! tr {
    ($text:literal) => {
        $crate::lang::t($text)
    };
    ($text:literal, $($value:expr),+ $(,)?) => {
        $crate::lang::fill($crate::lang::t($text), &[$(&$value),+])
    };
}

static POLISH: OnceLock<bool> = OnceLock::new();
static SAVED: OnceLock<Option<String>> = OnceLock::new();

/// Without a saved choice the interface follows the system language.
pub fn init(saved: Option<&str>) {
    let language = saved
        .map(str::to_owned)
        .or_else(sys_locale::get_locale)
        .unwrap_or_default();
    let _ = POLISH.set(language.to_lowercase().starts_with("pl"));
    let _ = SAVED.set(saved.map(str::to_owned));
}

/// Written back with the other appearance settings, so a choice survives.
pub fn saved() -> Option<&'static str> {
    SAVED.get()?.as_deref()
}

fn polish() -> bool {
    POLISH.get().copied().unwrap_or(false)
}

pub fn t(text: &str) -> &str {
    static KNOWN: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| TEXTS.iter().copied().collect());
    if polish() {
        KNOWN.get(text).copied().unwrap_or(text)
    } else {
        text
    }
}

pub fn fill(text: &str, values: &[&dyn Display]) -> String {
    let mut filled = String::new();
    let mut rest = text;
    let mut next = 0;
    while let Some((before, after)) = rest.split_once('{') {
        let (place, after) = after.split_once('}').unwrap_or(("", after));
        filled += before;
        let index = place.parse().unwrap_or(next);
        if let Some(value) = values.get(index) {
            filled += &value.to_string();
        }
        next += 1;
        rest = after;
    }
    filled + rest
}

#[derive(Clone, Copy)]
pub enum Noun {
    Item,
    Match,
    File,
    Folder,
}

/// "1 item", "2 items". Polish has a third form: "5 elementów".
pub fn count(n: u64, noun: Noun) -> String {
    let [one, few, many] = match (polish(), noun) {
        (false, Noun::Item) => ["item", "items", "items"],
        (false, Noun::Match) => ["match", "matches", "matches"],
        (false, Noun::File) => ["file", "files", "files"],
        (false, Noun::Folder) => ["folder", "folders", "folders"],
        (true, Noun::Item) => ["element", "elementy", "elementów"],
        (true, Noun::Match) => ["wynik", "wyniki", "wyników"],
        (true, Noun::File) => ["plik", "pliki", "plików"],
        (true, Noun::Folder) => ["folder", "foldery", "folderów"],
    };
    let word = match n {
        1 => one,
        _ if matches!(n % 10, 2..=4) && !matches!(n % 100, 12..=14) => few,
        _ => many,
    };
    format!("{n} {word}")
}

/// Decimal numbers use a comma in Polish.
pub fn decimal(text: String) -> String {
    if polish() {
        text.replace('.', ",")
    } else {
        text
    }
}

/// Puts the month name into a chrono format in place of `%b`.
pub fn date_format(format: &str, month0: u32) -> Cow<'_, str> {
    const MONTHS: [&str; 12] = [
        "sty", "lut", "mar", "kwi", "maj", "cze", "lip", "sie", "wrz", "paź", "lis", "gru",
    ];
    if polish() {
        format.replace("%b", MONTHS[month0 as usize]).into()
    } else {
        format.into()
    }
}

#[rustfmt::skip]
const TEXTS: &[(&str, &str)] = &[
    // Places
    ("FAVORITES", "ULUBIONE"),
    ("LOCATIONS", "LOKALIZACJE"),
    ("DRIVES", "DYSKI"),
    ("Home", "Katalog domowy"),
    ("Desktop", "Biurko"),
    ("Downloads", "Pobrane"),
    ("Documents", "Dokumenty"),
    ("Pictures", "Obrazy"),
    ("Applications", "Aplikacje"),
    ("Volumes", "Woluminy"),
    ("Local disk", "Dysk lokalny"),
    ("Removable drive", "Dysk wymienny"),
    ("Network drive", "Dysk sieciowy"),
    ("Optical drive", "Napęd optyczny"),
    ("RAM disk", "Dysk RAM"),
    ("Drive", "Dysk"),
    ("{} more…", "Jeszcze {}…"),
    // Toolbar
    ("Back", "Wstecz"),
    ("Forward", "Dalej"),
    ("Parent folder", "Folder nadrzędny"),
    ("Refresh", "Odśwież"),
    ("Go to folder", "Przejdź do folderu"),
    ("Filter files", "Filtruj pliki"),
    ("Search subfolders", "Szukaj w podfolderach"),
    ("Search in files", "Szukaj w plikach"),
    ("Search in files, except those Git ignores", "Szukaj w plikach, poza ignorowanymi przez Gita"),
    ("New tab", "Nowa karta"),
    ("New folder", "Nowy folder"),
    ("New file", "Nowy plik"),
    ("Copy path", "Kopiuj ścieżkę"),
    ("Toggle hidden files", "Pokaż lub ukryj ukryte pliki"),
    ("Show as list", "Pokaż jako listę"),
    ("Show as grid", "Pokaż jako siatkę"),
    ("Two panes", "Dwa panele"),
    ("Change theme", "Zmień motyw"),
    // List
    ("Name", "Nazwa"),
    ("Modified", "Zmieniono"),
    ("Type", "Typ"),
    ("Size", "Rozmiar"),
    ("Link", "Dowiązanie"),
    ("Folder", "Folder"),
    ("File", "Plik"),
    ("Searching…", "Szukam…"),
    ("No matches in this folder or below", "Brak wyników w tym folderze i podfolderach"),
    ("Loading…", "Wczytuję…"),
    ("Cannot read this folder", "Nie można odczytać tego folderu"),
    ("This folder is empty", "Ten folder jest pusty"),
    ("No matching files", "Brak pasujących plików"),
    // Menus
    ("Open", "Otwórz"),
    ("Preview", "Podgląd"),
    ("Open in New Tab", "Otwórz w nowej karcie"),
    ("Show in Folder", "Pokaż w folderze"),
    ("Open With…", "Otwórz za pomocą…"),
    ("Open with", "Otwórz za pomocą"),
    ("Show in Explorer", "Pokaż w Eksploratorze"),
    ("Reveal in Finder", "Pokaż w Finderze"),
    ("Open in Editor", "Otwórz w edytorze"),
    ("Open in Terminal", "Otwórz w terminalu"),
    ("Cut", "Wytnij"),
    ("Copy", "Kopiuj"),
    ("Paste", "Wklej"),
    ("Paste into Folder", "Wklej do folderu"),
    ("Copy Path", "Kopiuj ścieżkę"),
    ("Copy Paths", "Kopiuj ścieżki"),
    ("Copy Folder Path", "Kopiuj ścieżkę folderu"),
    ("Compress to ZIP", "Spakuj do ZIP"),
    ("Extract Here", "Rozpakuj tutaj"),
    ("Rename…", "Zmień nazwę…"),
    ("Move to Recycle Bin…", "Przenieś do Kosza…"),
    ("Move to Trash…", "Przenieś do Kosza…"),
    ("Properties", "Właściwości"),
    ("New Folder…", "Nowy folder…"),
    ("New File…", "Nowy plik…"),
    ("Undo", "Cofnij"),
    ("Select All", "Zaznacz wszystko"),
    // Status bar
    ("First {} matches, type more to narrow", "Pierwsze {} wyników, wpisz więcej, aby zawęzić"),
    ("{}   ·   Searching, {} checked", "{}   ·   Szukam, sprawdzono {}"),
    ("{}   ·   {} not searched", "{}   ·   pominięto {}"),
    ("{} selected", "zaznaczono {}"),
    ("{}% · {} of {}", "{}% · {} z {}"),
    ("Restarting…", "Uruchamiam ponownie…"),
    ("Waiting for tabs…", "Czekam na karty…"),
    ("Downloading update {}%", "Pobieram aktualizację {}%"),
    ("Restart and Update", "Uruchom ponownie i zaktualizuj"),
    ("Update failed: {}", "Aktualizacja nie powiodła się: {}"),
    ("Cancel", "Anuluj"),
    // Questions
    ("Several items are named “{}”", "Kilka elementów ma nazwę „{}”"),
    ("Keep Both adds numbers to repeated names and to names the folder already has.", "„Zachowaj oba” dopisuje numery do nazw, które się powtarzają lub już są w folderze."),
    ("Keep Both", "Zachowaj oba"),
    ("Replace", "Zastąp"),
    ("Skip", "Pomiń"),
    ("“{}” already exists in {}", "„{}” już istnieje w folderze {}"),
    ("{} of {} items already exist in {}", "W folderze {2} istnieje już {0} z {1} elementów"),
    ("Keep Both adds a number to the new name. Replace moves the existing item to the {}. Folders are replaced whole, not merged.", "„Zachowaj oba” dopisuje numer do nowej nazwy. „Zastąp” przenosi istniejący element do Kosza. Foldery są zastępowane w całości, nie łączone."),
    ("Move {} to the Recycle Bin?", "Przenieść {} do Kosza?"),
    ("Move {} to the Trash?", "Przenieść {} do Kosza?"),
    ("Move", "Przenieś"),
    // File operations
    ("“{}”", "„{}”"),
    ("Cut {} · Paste to move", "Wycięto: {} · Wklej, aby przenieść"),
    ("Could not track clipboard · Copied instead", "Nie udało się śledzić schowka · Skopiowano zamiast wycięcia"),
    ("Copied {} to clipboard", "Skopiowano do schowka: {}"),
    ("No files on the clipboard", "W schowku nie ma plików"),
    ("Clipboard changed, paste again", "Schowek się zmienił, wklej ponownie"),
    ("Moving…", "Przenoszę…"),
    ("Copying…", "Kopiuję…"),
    ("Moved to {}", "Przeniesiono do {}"),
    ("Copied to {}", "Skopiowano do {}"),
    ("Compressing…", "Pakuję…"),
    ("Extracting…", "Rozpakowuję…"),
    ("Extracted", "Rozpakowano"),
    ("Created", "Utworzono"),
    ("Moved to the Recycle Bin", "Przeniesiono do Kosza"),
    ("Moved to the Trash", "Przeniesiono do Kosza"),
    ("Moving to Trash…", "Przenoszę do Kosza…"),
    ("Moving to Recycle Bin…", "Przenoszę do Kosza…"),
    ("Untitled.txt", "Bez tytułu.txt"),
    ("Enter a single valid name", "Wpisz jedną poprawną nazwę"),
    ("Creating file…", "Tworzę plik…"),
    ("Creating folder…", "Tworzę folder…"),
    ("Renaming…", "Zmieniam nazwę…"),
    ("Rename", "Zmień nazwę"),
    ("Create", "Utwórz"),
    ("Renamed from “{}”", "Zmieniono nazwę z „{}”"),
    ("{} done · {}", "Wykonano: {} · {}"),
    ("Skipped {}", "Pominięto: {}"),
    ("Nothing to undo", "Nie ma czego cofnąć"),
    ("Putting back…", "Przywracam…"),
    ("Put back", "Przywrócono"),
    ("Those items are already gone", "Tych elementów już nie ma"),
    ("Undone, now in the Recycle Bin", "Cofnięto, teraz w Koszu"),
    ("Undone, now in the Trash", "Cofnięto, teraz w Koszu"),
    ("Undoing…", "Cofam…"),
    ("Undone", "Cofnięto"),
    ("Copy to {}", "Kopiuj do {}"),
    ("Move to {}", "Przenieś do {}"),
    ("Wait for the current operation", "Poczekaj na koniec bieżącej operacji"),
    ("Drop on a folder", "Upuść na folder"),
    // Transfer errors
    ("Recycle Bin", "Kosz"),
    ("Trash", "Kosz"),
    ("Missing parent folder", "Brak folderu nadrzędnego"),
    ("Choose a destination folder", "Wybierz folder docelowy"),
    ("Cannot transfer a volume root", "Nie można przenieść ani skopiować całego woluminu"),
    ("Cannot transfer a folder into itself or a subfolder", "Nie można umieścić folderu w nim samym ani w jego podfolderze"),
    ("More than one item is named “{}”", "Więcej niż jeden element ma nazwę „{}”"),
    ("{} already exists", "{} już istnieje"),
    ("Cannot replace {} because it is, or contains, an item being transferred", "Nie można zastąpić {}, bo jest to przenoszony element albo go zawiera"),
    ("Could not put {} back. It is now at {}", "Nie udało się przywrócić {}. Teraz jest w {}"),
    ("Could not move {} to the {}", "Nie udało się przenieść {0} do Kosza"),
    ("The old {} is in the {}, but the new one could not take its place", "Stary element {0} jest w Koszu, ale nowy nie mógł zająć jego miejsca"),
    ("{} changed while it was being copied", "{} zmienił się podczas kopiowania"),
    ("Could not place the copy of {}", "Nie udało się umieścić kopii {}"),
    ("The complete copy is at {}, but the original at {} could not be fully removed", "Pełna kopia jest w {}, ale oryginału w {} nie udało się całkiem usunąć"),
    ("The copy of {} is incomplete", "Kopia {} jest niepełna"),
    ("The copy does not match the original", "Kopia różni się od oryginału"),
    ("{} changed after it was copied", "{} zmienił się po skopiowaniu"),
    ("Transfer canceled", "Operację anulowano"),
    ("Missing file name", "Brak nazwy pliku"),
    (" copy", " kopia"),
    ("Unsupported reparse point at {}", "Nieobsługiwany punkt ponownej analizy: {}"),
    ("Unsupported file at {}", "Nieobsługiwany plik: {}"),
    ("Cannot move between volumes. Copy the item first.", "Nie można przenieść między woluminami. Najpierw skopiuj element."),
    ("Not a file path", "To nie jest ścieżka do pliku"),
    ("{} is not in the Recycle Bin", "{} nie ma w Koszu"),
    // Archives
    ("Canceled", "Anulowano"),
    ("The file is larger than it should be", "Plik jest większy, niż powinien"),
    ("ZIP cannot store the name of {}", "ZIP nie może zapisać nazwy {}"),
    ("ZIP cannot store {}", "ZIP nie może zapisać {}"),
    ("Nothing selected", "Nic nie zaznaczono"),
    ("Cannot compress a whole drive", "Nie można spakować całego dysku"),
    ("Archive", "Archiwum"),
    ("Missing folder", "Brak folderu"),
    ("This is not a readable ZIP file", "Nie można odczytać tego pliku ZIP"),
    ("ZIP files with a password are not supported", "Pliki ZIP z hasłem nie są obsługiwane"),
    ("Unsafe name in the archive: {}", "Niebezpieczna nazwa w archiwum: {}"),
    ("This archive is empty", "To archiwum jest puste"),
    ("Could not unpack {}", "Nie udało się rozpakować {}"),
    ("Could not mark a downloaded file", "Nie udało się oznaczyć pobranego pliku"),
    // Preview
    ("Folder · {}", "Folder · {}"),
    ("No preview for this kind of file", "Brak podglądu dla tego rodzaju pliku"),
    ("This file is empty", "Ten plik jest pusty"),
    ("{} · Showing the beginning", "{} · Pokazano początek"),
    ("Previous page", "Poprzednia strona"),
    ("Next page", "Następna strona"),
    ("{} of {}", "{} z {}"),
    ("Close", "Zamknij"),
    ("No preview for this file", "Brak podglądu dla tego pliku"),
    ("The preview took too long", "Podgląd trwał zbyt długo"),
    ("Could not read this PDF", "Nie można odczytać tego pliku PDF"),
    ("This page is empty", "Ta strona jest pusta"),
    ("Preview failed", "Podgląd nie powiódł się"),
    ("Could not read the picture", "Nie można odczytać obrazu"),
    ("No files selected", "Nie zaznaczono plików"),
    ("Could not copy files to the clipboard", "Nie udało się skopiować plików do schowka"),
    ("Could not read the file path", "Nie udało się odczytać ścieżki pliku"),
    // Properties
    ("Unknown", "Nieznana"),
    ("Items", "Elementy"),
    ("Several locations", "Różne lokalizacje"),
    ("Location", "Lokalizacja"),
    ("{} file", "Plik {}"),
    ("Kind", "Rodzaj"),
    ("{} ({} bytes)", "{} (bajty: {})"),
    ("Link target", "Cel dowiązania"),
    ("Permissions", "Uprawnienia"),
    ("Owner", "Właściciel"),
    ("Read-only", "Tylko do odczytu"),
    ("Hidden", "Ukryty"),
    ("System", "Systemowy"),
    ("Archived", "Archiwalny"),
    ("None", "Brak"),
    ("Attributes", "Atrybuty"),
    ("  Counting…", "  Liczę…"),
    ("Contains", "Zawiera"),
    ("Not readable", "Nie do odczytu"),
    // Converting
    ("Convert…", "Konwertuj…"),
    ("Convert", "Konwertuj"),
    ("Convert {}", "Konwertuj {}"),
    ("Convert “{}”", "Konwertuj „{}”"),
    ("Select photos or videos to convert", "Zaznacz zdjęcia lub filmy do konwersji"),
    ("Videos", "Filmy"),
    ("Photos", "Zdjęcia"),
    ("Format", "Format"),
    ("Resolution", "Rozdzielczość"),
    ("Quality", "Jakość"),
    ("Frame rate", "Klatki"),
    ("Sound", "Dźwięk"),
    ("Metadata", "Metadane"),
    ("No change", "Bez zmian"),
    ("Sound only · M4A", "Sam dźwięk · M4A"),
    ("No sound", "Bez dźwięku"),
    ("{} fps", "{} kl./s"),
    ("Up to {} px", "Do {} px"),
    ("Keep date and place", "Zachowaj datę i miejsce"),
    ("Remove", "Usuń"),
    ("Save in", "Zapisz w"),
    ("Same folder as the original", "Ten sam folder co oryginał"),
    ("Another folder…", "Inny folder…"),
    ("Save Here", "Zapisz tutaj"),
    ("Reading files…", "Czytam pliki…"),
    ("Cannot be read: {}", "Nie do odczytania: {}"),
    ("about {}", "ok. {}"),
    ("Waiting", "W kolejce"),
    ("Converting…", "Konwertuję…"),
    ("{} · {} left", "{} · zostało {}"),
    ("Done", "Gotowe"),
    ("Converting {} of {}", "Konwertuję {} z {}"),
    ("Converted {} of {}", "Skonwertowano {} z {}"),
    ("Finished in {}", "Gotowe w {}"),
    ("Total {}%", "Razem {}%"),
    ("Converted {} · {} saved", "Skonwertowano {} · mniej o {}"),
    ("Converted {}", "Skonwertowano {}"),
    ("Minimize", "Minimalizuj"),
    ("Stop", "Przerwij"),
    ("Show files", "Pokaż pliki"),
    ("Stop converting and quit?", "Przerwać konwersję i zamknąć?"),
    ("Files that are already finished stay.", "Gotowe pliki zostaną."),
    ("Stop and Quit", "Przerwij i zamknij"),
    ("Waiting for the conversion…", "Czekam na koniec konwersji…"),
    ("ffmpeg is missing. Install Better Files again.", "Brakuje ffmpeg. Zainstaluj Better Files ponownie."),
    ("Could not read this video", "Nie można odczytać tego filmu"),
    ("This video has no sound", "Ten film nie ma dźwięku"),
    ("This computer cannot make {} videos", "Ten komputer nie potrafi tworzyć filmów {}"),
    ("Videos are converted by ffmpeg. Show its license", "Filmy konwertuje ffmpeg. Pokaż jego licencję"),
    ("Could not start ffmpeg", "Nie udało się uruchomić ffmpeg"),
    ("Could not convert: {}", "Nie udało się skonwertować: {}"),
    ("Windows cannot read this kind of picture", "Windows nie potrafi odczytać tego rodzaju obrazu"),
    // Other apps
    ("Open failed: {}", "Nie udało się otworzyć: {}"),
    ("Could not open the application picker", "Nie udało się otworzyć wyboru aplikacji"),
    ("Could not open this item with the selected application", "Nie udało się otworzyć elementu w wybranej aplikacji"),
    ("Could not open the application picker ({})", "Nie udało się otworzyć wyboru aplikacji ({})"),
    ("Path is not absolute", "Ścieżka nie jest bezwzględna"),
    ("Could not open {}: {}", "Nie udało się otworzyć {}: {}"),
    ("No code editor found. Set \"editor\" in tools.json", "Nie znaleziono edytora kodu. Ustaw \"editor\" w tools.json"),
    ("Could not open this file in a text editor", "Nie udało się otworzyć pliku w edytorze tekstu"),
    ("Scripts are not supported in tools.json: {}", "Skrypty w tools.json nie są obsługiwane: {}"),
    ("Could not start {}: {}", "Nie udało się uruchomić {}: {}"),
    ("Detached HEAD", "Odłączony HEAD"),
];

// GPUI exports its own `test`.
#[core::prelude::v1::test]
fn every_text_has_a_polish_version() -> anyhow::Result<()> {
    let places = |text: &str| text.matches('{').count();
    let known: HashMap<_, _> = TEXTS.iter().copied().collect();
    assert_eq!(known.len(), TEXTS.len(), "a text is listed twice");
    let used = regex::Regex::new(r#"\btr!\(\s*"((?:[^"\\]|\\.)*)""#)?;
    let mut sources = String::new();
    for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))? {
        let path = file?.path();
        if !path.ends_with("lang.rs") {
            sources += &std::fs::read_to_string(path)?;
        }
    }
    let missing: Vec<_> = used
        .captures_iter(&sources)
        .map(|found| found[1].replace("\\\"", "\""))
        .filter(|text| !known.contains_key(text.as_str()))
        .collect();
    assert!(missing.is_empty(), "no Polish for {missing:?}");
    let unused: Vec<_> = known
        .keys()
        .filter(|text| !sources.contains(&format!("{text:?}")))
        .collect();
    assert!(unused.is_empty(), "never used: {unused:?}");
    for (english, polish) in TEXTS {
        // Polish can leave out a place, such as the name of the Trash.
        assert!(places(polish) <= places(english), "{english}");
    }
    assert_eq!(fill("{2} {0}", &[&1, &2, &3]), "3 1");
    Ok(())
}
