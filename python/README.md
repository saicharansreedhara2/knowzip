# knowzip

Ask questions about the files inside a ZIP, privately on your own computer. Answers come from your documents, with sources you can check, and nothing is uploaded anywhere.

```bash
pip3 install knowzip
```

This installs the **`knowzip` command** (it is a compiled program shipped inside the package, like `ruff` or `uv`; there is no Python API). Then:

```bash
knowzip models download multilingual-e5-small-fp16     # one-time, asks before downloading (about 250 MB)
knowzip build my-folder/ report.pdf -o kb.zip --embed  # any mix of files and folders
knowzip search kb.zip "notice period"
knowzip ask    kb.zip "How many days of leave do staff get?"
knowzip --help
```

The resulting `kb.zip` is a normal ZIP: any unzip tool opens it and gets your original files. KnowZIP only adds a hidden search index inside.

- **Answers need a model.** On Apple silicon Macs the package can run answer models itself (`knowzip models list` shows what fits). On other systems answers use a local [Ollama](https://ollama.com) server if you have one; otherwise you still get the matching passages with their sources.
- **There is also a desktop app** with drag and drop, previews, a setup wizard and more. It is a separate download, not part of `pip`.
- Supported files: text, code, Markdown, CSV, JSON, XML, HTML, RTF, PDF, Word, PowerPoint, Excel and OpenDocument spreadsheets.

Project home, documentation and source: https://github.com/saicharansreedhara2/knowzip. MIT licensed.
