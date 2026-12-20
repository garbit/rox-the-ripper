var e=`LEGAL NOTICE AND DISCLAIMER
===========================

Please read this before using RoxTheRipper ("the Software"). By installing
or using the Software you accept these terms. If you do not accept them, do
not install or use it.


1. What the Software is for
---------------------------

The Software organises a personal media library. It helps you make personal
copies of discs that you own, where the law where you live allows it, and it
names and files video files you already have so that media-server software
such as Jellyfin or Plex can display them.

It is not intended for, and must not be used for, copying discs you do not
own, sharing or distributing copies, or any other infringement of copyright.


2. What the Software does and does not do
-----------------------------------------

- It contains no code that decrypts discs or circumvents copy protection or
  any other technological protection measure, and it contains no decryption
  keys.
- It does not include MakeMKV or any decryption library. Copying a disc
  requires MakeMKV, separate third-party software that you licence yourself,
  from its publisher, under that publisher's terms. The Software starts the
  copy of MakeMKV installed on your computer, reads what it reports, and
  saves the settings it needs (such as which languages to keep) and any
  registration key you enter in MakeMKV's own settings file.
- On a Mac, and only when you ask it to, it downloads MakeMKV's installer
  from the publisher's website (makemkv.com), checks it against the checksum
  the publisher gives, and installs it. Asking for this means accepting
  MakeMKV's licence. On Windows and Linux you install MakeMKV yourself.
- It does not download, upload, stream or share video, and it has no feature
  for sending copies to anyone.
- It collects no information about you, your discs or your library. To
  identify a film or series it sends search terms (such as a disc's name and
  running times) to The Movie Database (TMDB), using an API key you supply.
  Only if you turn them on in Settings, it also sends a fingerprint of each
  disc (made from the sizes of the disc's files) to TheDiscDB to look the disc
  up, asks a Jellyfin or Plex server you choose to look for new files, and
  sends a short message about each finished disc to a web address you name.
  Choosing a Plex server means signing in on plex.tv, Plex's own website,
  which learns that this Software asked on your behalf.
- Only if you add an OpenSubtitles key in Settings, and then only each time
  you ask it to work out a disc's episodes from its subtitles, it signs in to
  OpenSubtitles with the key, username and password you gave, asks for the
  published subtitles of that series' episodes, and downloads them to compare
  with what is said on the disc.


3. Your responsibility
----------------------

Copyright law differs between countries, and in many places copying a disc,
even one you own, or bypassing its copy protection, is unlawful. For example,
the United Kingdom currently has no general exception for private copying,
and the United States prohibits circumventing copy protection under 17 U.S.C.
§ 1201 except where an exemption applies.

You alone are responsible for making sure that your use of the Software, and
of any third-party software it starts, is lawful where you are. If you are
not sure, do not use it, or get advice from a qualified lawyer. Nothing in
this project is legal advice.


4. No warranty
--------------

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE, NON-INFRINGEMENT, AND THAT IT IS LAWFUL TO
USE IN ANY PARTICULAR COUNTRY.


5. Limitation of liability
--------------------------

TO THE FULLEST EXTENT PERMITTED BY LAW, IN NO EVENT SHALL THE AUTHORS,
CONTRIBUTORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES, FINES,
PENALTIES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR ITS
USE, INCLUDING, WITHOUT LIMITATION, ANY USE THAT INFRINGES COPYRIGHT OR
BREACHES ANY LAW, ANY LOSS OF OR DAMAGE TO DATA, FILES, DISCS OR EQUIPMENT,
AND ANY CLAIM BROUGHT BY A THIRD PARTY.

You agree to use the Software at your own risk and to indemnify the authors
and contributors against any claim arising from your use of it in breach of
this notice or of the law.

Nothing in this notice excludes or limits liability that cannot be excluded
or limited by law.


6. Third parties and trademarks
-------------------------------

The Software is an independent project. It is not affiliated with, endorsed
by or sponsored by GuinpinSoft (MakeMKV), the MKVToolNix project, the
Jellyfin project, Plex, TMDB, TheDiscDB, OpenSubtitles, the DVD Format/Logo
Licensing Corporation, Apple, Microsoft or any film studio or rights holder.
All names and trademarks belong to their owners and are used only to describe
what the Software works with.

This product uses the TMDB API but is not endorsed or certified by TMDB.

Third-party software that the Software starts, or downloads when you ask it
to (such as MakeMKV and MKVToolNix), is governed by its own licence, which
you accept with its publisher, not with this project.

The Software is built from open-source components. Their licences are listed
in the file THIRD-PARTY-LICENSES.txt that comes with each download.


7. Licence
----------

The Software's source code is licensed under the MIT licence; see the LICENSE
file. This notice adds to the MIT licence and does not restrict the rights it
grants.


8. Concerns
-----------

If you believe anything in this project infringes your rights, please open
an issue on the project's GitHub page and it will be looked into promptly.
`;export{e as default};