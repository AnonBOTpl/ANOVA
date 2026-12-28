<div align="center">

<img src="app/src-tauri/icons/icon.png" alt="ANOVA" width="128">

# ANOVA

**Spokojny, nowoczesny klient BitTorrent dla Windows**
Zbudowany w Ruście, Tauri 2 i Vue 3 na silniku libtorrent.

[![Wydanie](https://img.shields.io/github/v/release/AnonBOTpl/ANOVA?label=wydanie&color=f5a623)](https://github.com/AnonBOTpl/ANOVA/releases/latest)
[![Pobrania](https://img.shields.io/github/downloads/AnonBOTpl/ANOVA/total?label=pobrania&color=f5a623)](https://github.com/AnonBOTpl/ANOVA/releases)
[![Licencja: MIT](https://img.shields.io/badge/licencja-MIT-blue.svg)](LICENSE)
[![Platforma](https://img.shields.io/badge/platforma-Windows-0078D6?logo=windows&logoColor=white)](#-pobieranie)
[![Rust](https://img.shields.io/badge/Rust-stable-orange?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Tauri](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)](https://tauri.app/)

**[English](README.md) · [Polski](README.pl.md)**

**🌐 Strona projektu: [anonbotpl.github.io/ANOVA](https://anonbotpl.github.io/ANOVA/)**

</div>

## ⬇️ Pobieranie

👉 **[Pobierz najnowszy instalator dla Windows](https://github.com/AnonBOTpl/ANOVA/releases/latest)**

Instalator (`ANOVA_<wersja>_x64-setup.exe`) instaluje się dla bieżącego
użytkownika — bez praw administratora. Zmiany w kolejnych wersjach opisuje
[CHANGELOG.md](CHANGELOG.md).

> **Uwaga o SmartScreenie:** instalator nie jest jeszcze podpisany cyfrowo,
> więc Windows SmartScreen może ostrzec, że nie rozpoznaje aplikacji. To
> normalne przy nowym, niepodpisanym instalatorze. Jeśli pobrałeś go z
> oficjalnej strony Releases powyżej, wybierz **Więcej informacji →
> Uruchom mimo to**.

> **Status: 1.0.1.** Pierwsze stabilne wydanie, teraz z własnym instalatorem.

## 📸 Zrzuty ekranu

![Pliki, priorytety, postęp](docs/screenshots/anova-pliki-pl.png)

![Podsumowanie zadania](docs/screenshots/anova-podsumowanie-pl.png)

![Uczestnicy, flagi, bany](docs/screenshots/anova-uczestnicy-pl.png)

![Motywy, zasobnik, aktualizacje](docs/screenshots/anova-ustawienia-pl.png)

## ✨ Funkcje

- Dodawanie torrentów z magnetów i plików `.torrent`, z podglądem
  zawartości i wyborem plików przed pobieraniem. Magnet otwiera od razu
  standardowe okno dodawania, z linią postępu metadanych i przyciskiem
  „Dodaj teraz”; trackery wklejone w oknie pomagają zdobyć metadane.
- Interfejs polski/angielski: język wybierasz w ustawieniach albo ANOVA
  podąża za językiem systemu.
- Pauza i wznawianie zadań; pobrania przeżywają restart, łącznie z danymi
  wznowienia, więc kontynuują tam, gdzie skończyły.
- Pobieranie sekwencyjne per zadanie — początek filmu można podejrzeć,
  zanim pobierze się cały plik.
- Kategorie z opcjonalnymi katalogami docelowymi, przypisywane z menu
  zadania albo okna dodawania, z pigułkami filtrów kategorii.
- Limity pobierania/wysyłania globalne i per torrent. Limity zadania można
  ustawić wprost w oknie dodawania.
- Status trackerów na żywo: każdy tracker pokazuje, czy działa, ostrzega
  czy zgłasza błąd, ilu peerów zwrócił oraz liczby seed/leech, gdy są
  dostępne. Trackery sortują się po stanie i można je usuwać zbiorczo.
  ANOVA ogłasza się do każdego tieru trackerów, więc wklejona publiczna
  lista daje peerów ze wszystkich wpisów, nie tylko pierwszego.
- Zakładka Uczestnicy: połączeni peerzy wybranego zadania, sortowalne
  kolumny, banowanie IP prawoklikiem do pliku `bans.txt` i opcjonalna
  lista blokad `ipfilter.dat` w formacie eMule.
- Szczegółowa Aktywność z kategoriami, poziomami i filtrami; powtórki
  łączą się w jeden wpis zamiast zalewać log.
- Przenoszenie danych zadania do innego katalogu albo wskazanie
  istniejących danych na dysku i ich weryfikacja.
- Priorytety plików i postęp per plik w zakładce Pliki, gdzie pasek
  pokazuje, które części pliku są pobrane.
- Kopiowanie magneta zadania i eksport pliku `.torrent` z menu zadania.
- Zaznaczanie wielu zadań Ctrl/Shift+klik albo ramką, potem wspólna pauza,
  wznowienie lub usuwanie.
- Kolumny w całej aplikacji: kolejność przeciąganiem nagłówków, widoczność
  prawym klikiem, szerokość przeciąganiem krawędzi. Układ pamiętany między
  uruchomieniami.
- Zasobnik systemowy z działaniem w tle oraz opcjonalne sprawdzanie
  nowych wydań przy starcie.
- Motywy kolorystyczne, domyślnie ciepły grafit z bursztynem oraz czytelny
  jasny motyw.
- Menu kontekstowe ze sprawdzaniem i ponownym ogłaszaniem oraz edycją
  trackerów.

ANOVA jest zwykłym klientem BitTorrent: jak inne klienty łączy się z
peerami bezpośrednio i nie ukrywa Twojego adresu IP.

## 🗺️ Plany

Planowane, jeszcze niezaimplementowane:

- Kolejne języki interfejsu poza polskim i angielskim.
- Wbudowana wyszukiwarka torrentów.
- Priorytet zadania dzielący łącze między pobrania.

## 🔨 Budowanie ze źródeł

ANOVA buduje się obecnie **tylko na Windows**. Potrzebujesz:

- Rusta (stable, toolchain MSVC)
- Node.js i npm
- Visual Studio 2022 lub nowszego (Build Tools albo Community) z
  obciążeniem Desktop development with C++ (MSVC, CMake, Ninja). Skrypty
  build same znajdują instalację przez `vswhere`, więc edycja, wersja i
  dysk instalacji nie mają znaczenia.

### Zależności silnika nie ma w repozytorium

Uczciwie: świeży klon **nie buduje się od razu**. Silnik libtorrent i jego
natywne zależności (pakiety vcpkg jak libtorrent i OpenSSL, libclang,
wiązania Rusta i lokalny Cargo home) mieszkają w `poc/libtorrent/deps/`,
co ma ok. 15 GB i celowo nie ma tego w gicie. Skrypty build oczekują, że
ten katalog istnieje. Dopóki zależności nie będą odtwarzalne ze świeżego
klona, budowanie wymaga odtworzenia `deps/` samemu. Dla większości osób
instalator ze strony Releases jest właściwą drogą.

### Komendy

Gdy zależności są na miejscu, z korzenia repozytorium:

```bat
cd app
npm install
app.bat build
```

Tryby `app.bat` to m.in. `build`, `release`, `installer`, `test`,
`test-core`, `test-engine`, `test-shell`, `test-web`, `fmt` i `clippy`.
Pełna lista: `app.bat help`. Każdy przebieg pisze log w `app/logs/`.

Sam frontend (bez Rusta i silnika) można podejrzeć w przeglądarce na
danych mocka:

```bat
cd app
npm install
npm run dev:mock
```

potem otwórz `http://127.0.0.1:5173/?mock=1`. Mock nigdy nie włącza się
w prawdziwej aplikacji.

## 📦 Wersjonowanie i changelog

ANOVA trzyma się [Semantic Versioning](https://semver.org/). Wersja jest
podbijana przy wydaniu, nie per commit; zmiany zbierają się pod
`Unreleased`. Szczegóły: [CHANGELOG.md](CHANGELOG.md).

## 🤝 Współpraca

Zgłoszenia i małe pull requesty mile widziane; trzymaj zmiany w jednym
temacie i dokładaj testy, gdzie to praktyczne. Zobacz
[CONTRIBUTING.md](CONTRIBUTING.md). Nie ma SLA wsparcia — to osobisty
projekt.

## 📄 Licencja

ANOVA jest na licencji [MIT](LICENSE). Komponenty third-party (libtorrent,
wiązania Rusta, Tauri, Vue i inne) zachowują własne licencje; zobacz
[THIRD-PARTY.md](app/src-tauri/THIRD-PARTY.md).
