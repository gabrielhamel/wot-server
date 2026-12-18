# WG Toolkit

The following `wot-server` sources contain code adapted from WG Toolkit under
the MIT license below.

- The garage compatibility modules in
  `src/accounts/src/infrastructure/client/` and their readers in `src/resources/src/catalog/`, and the Player Sessions account schema and
  bootstrap settings, originated from revision
  `ee50535b10e192b80f11ce5558d2ca45d54c3233`.
- The Mercury login and garage wire implementation in
  `src/shared-infrastructure/mercury/src/mercury/`, and the script definition reader in `src/resources/src/script.rs`, and the binary codecs in
  `src/shared-infrastructure/mercury/src/client_formats/` and `src/resources/src/pxml/`, were adapted from the hardened reference revision
  `f3b1f2b7c515183c0827735ce2e58f7802fc13b3`.

- The collision extraction in `tools/wot-extract/src/infrastructure/obstacles/`
  adapts the compiled space and Havok readers from revision
  `54204789d8c009330f178f6aa88ecf10f5d1f8a9`.

MIT License

Copyright (c) 2022 Théo Rozier

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
