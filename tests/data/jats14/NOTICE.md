# Provenance and license notice — vendored JATS validation schemas

Recorded 2026-11-28 by direct inspection of the vendored files' own headers
(retrieved from https://jats.nlm.nih.gov/archiving/1.4/xsd/ and listed in
`schema-manifest.json`). This notice reports what each file and its
distributing source actually say. It makes no independent legal
determination; verify current terms with the maintaining body before any
redistribution beyond this repository's offline-validation use. No file
bytes are modified.

## Group 1 — NLM JATS package files
`JATS-archivearticle1-4.xsd`, `JATS-archivearticle1-4-elements.xsd`,
`standard-modules/module-ali.xsd` (the ALI-1.01-derived module as published
inside the JATS 1.4 package; its own header documents the NISO ALI lineage).
These carry no in-file copyright or license block. They are distributed by
the National Library of Medicine within the JATS 1.4 package, and NLM's site
policy (https://www.ncbi.nlm.nih.gov/home/about/policies/, text as published
April 2022) states:

> Information that is created by or for the US government on this site is
> within the public domain. Public domain information on the National Library
> of Medicine (NLM) Web pages may be freely distributed and copied. However,
> it is requested that in any subsequent use of this work, NLM be given
> appropriate acknowledgment.

This notice quotes that policy and provides the requested acknowledgment.
Whether that general policy places these specific schema files in the public
domain is not determined here; they are vendored as published by NLM for
offline validation.

## Group 2 — MathML closure (`standard-modules/mathml2/**`, 30 files)
Each file's documentation block contains the following text, reproduced
between the fences EXACTLY as stored - leading spaces and the trailing
space after ``xlink.xsd``-style artifacts included; a repository test
asserts these fences are literal substrings of the source files, so this
fidelity is machine-enforced, not claimed:

```text
  Copyright &#251; 2002 World Wide Web Consortium, (Massachusetts Institute
  of Technology, Institut National de Recherche en Informatique et en
  Automatique, Keio University). All Rights Reserved. See
  http://www.w3.org/Consortium/Legal/.
```

The entry file's documentation block additionally states (exact bytes):

```text
  This is an XML Schema for MathML.
  Author: St&#233;phane Dalmas, INRIA.
```

That is all the files themselves assert: a W3C copyright notice ending in a
reference to ``http://www.w3.org/Consortium/Legal/.`` - the notice names no
specific license, and none is asserted here.

## Group 3 — XLink schema (`standard-modules/xlink.xsd`)
Its header comments, reproduced exactly (machine-verified substring):

```text
<!-- METS XLink Schema, v. 2, Nov. 15, 2004 -->
<!--* Downloaded 27 April 2012 from http://www.loc.gov/standards/mets/xlink.xsd 
    * and modified as noted. *-->
<!--* Some cosmetic changes to line breaks. *-->
<!--* Add top-level declaration of xlink:type. *-->
```

Per that header the file is a Library of Congress METS-published schema
modified by the JATS editors; it carries no W3C notice. The linked LOC page
is a PROVENANCE reference only - these files do not state licensing terms
there or here, and none is asserted.

## Group 4 — XML namespace schema (`standard-modules/xml.xsd`)
The file self-describes ("About the XML namespace", w3.org origin) and points
to `http://www.w3.org/XML/1998/namespace.html`. That link is a PROVENANCE
reference; it documents the namespace and is not characterized here as a
licensing terms page. No terms are asserted for this file beyond "vendored
as published within the JATS 1.4 package for offline validation".

## Correction history
* 2026-11-28 (v1): blanket public-domain claim for the whole closure — wrong.
* 2026-11-28 (v2): per-group rewrite, but paraphrases were labeled
  "verbatim" and two claims exceeded their sources — corrected here (v3)
  after independent review; all quotations now byte-faithful to the files.

* 2026-11-28 (v4): markdown re-indentation had silently altered the
  'verbatim' blocks' leading whitespace and one trailing space; quotations are now
  fenced exact substrings with an enforcing test, and LOC/W3C links are labeled
  provenance references, not terms pages.
