## Panduan Sintaks Project Fluent (.ftl) (Format Sumber Polyglot)
- Pesan menggunakan `message-id = Value` dengan baris lanjutan yang diindentasi untuk pola multibaris; komentar `#`, `##`, `###` mendokumentasikan pesan atau grup.
- Placeable mereferensikan variabel sebagai `{ $name }` atau memanggil fungsi bawaan seperti `{ NUMBER($count) }`.
- Atribut dilampirkan pada sebuah pesan melalui `.attr = Value` (diindentasi di bawah pesan).
- Istilah dimulai dengan `-` (mis. `-brand-name = Polyglot`) dan direferensikan sebagai `{ -brand-name }`.
- Ekspresi seleksi menangani plural/varian dan WAJIB menandai tepat satu varian default dengan `*`:
  ```ftl
  items-count =
      { $count ->
          [one] You have { $count } item.
         *[other] You have { $count } items.
      }
  ```
- Gunakan kategori plural CLDR yang sesuai untuk setiap bahasa target (`zero`, `one`, `two`, `few`, `many`, `other`) dan pertahankan ID pesan, atribut, referensi istilah, serta nama `$variable` secara persis.
