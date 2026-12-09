#!/usr/bin/env bash
# Linker per la cross-compilazione Windows con mingw (target x86_64-pc-windows-gnu).
#
# `dx bundle --platform windows` aggiunge sempre i flag del linker MSVC
# `/SUBSYSTEM:WINDOWS` e `/ENTRY:mainCRTStartup` (dioxus-cli 0.7, build/request.rs), anche
# quando il target è -gnu: il linker di mingw li prende per nomi di file e fallisce.
# Qui si traducono nell'equivalente mingw (`-mwindows`: niente console) e si passa il resto a gcc.
args=()
for a in "$@"; do
  case "$a" in
    /SUBSYSTEM:WINDOWS) args+=(-mwindows) ;;
    /SUBSYSTEM:*|/ENTRY:*) ;;
    *) args+=("$a") ;;
  esac
done
exec x86_64-w64-mingw32-gcc "${args[@]}"
