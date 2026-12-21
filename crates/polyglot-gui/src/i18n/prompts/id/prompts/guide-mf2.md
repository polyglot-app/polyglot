## Panduan Sintaks ICU MessageFormat 2 (.mf2) (Format Sumber Polyglot)
- Setiap entri berbentuk `message-id = <MF2 message>` (nilai multibaris diindentasi pada baris lanjutan; komentar `#`, `##`, `###` menjelaskan kunci atau bagian).
- Pesan sederhana berisi teks dan ekspresi seperti `{$name}` atau `{$count :number}`:
  `greeting = Hello, {$name}!`
- Pesan kompleks menggunakan deklarasi (`.input`, `.local`) dan/atau selektor `.match`, dengan setiap badan varian dibungkus kurung kurawal ganda `{{...}}`:
  ```mf2
  items-count =
      .input {$count :number}
      .match $count
      one {{You have {$count} item.}}
      *   {{You have {$count} items.}}
  ```
- Setiap `.match` WAJIB menyertakan varian cadangan default `*`.
- Gunakan kategori plural CLDR yang sesuai untuk setiap bahasa target (mis. `one`/`other` untuk bahasa Inggris/Jerman/Spanyol; `one`/`few`/`many`/`other` untuk bahasa Polandia/Rusia/Ukraina; `zero`/`one`/`two`/`few`/`many`/`other` untuk bahasa Arab; `*` hanya untuk bahasa Jepang/Tiongkok/Korea).
- Escape `{`, `}`, dan `|` literal di dalam rentang kutipan/teks sebagai `\{`, `\}`, `\|`.
- Pertahankan tag markup inline (`{#b}...{/b}`, `{#link}...{/link}`) dan nama variabel yang persis sama (`{$var}`).
