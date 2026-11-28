# Provenance and license notice — vendored JATS validation schemas

Recorded 2026-11-28 by direct inspection of the vendored files' own headers
(retrieved from https://jats.nlm.nih.gov/archiving/1.4/xsd/ and listed in
`schema-manifest.json`). This notice states what each group's in-file header
and its distributing source say; it makes no independent legal determination.
Verify current terms with the maintaining body before any redistribution
beyond this repository's offline-validation use. No file bytes are modified.

## Group 1 — NLM JATS package files
`JATS-archivearticle1-4.xsd`, `JATS-archivearticle1-4-elements.xsd`,
`standard-modules/module-ali.xsd` (the ALI 1.0.1-derived module as published
inside the JATS 1.4 package).
Distributed by the National Library of Medicine as part of JATS on
jats.nlm.nih.gov. The files themselves carry no in-file copyright or license
block. NLM's published statement, quoted from
https://www.ncbi.nlm.nih.gov/home/about/policies/ (as of April 2022, the
basis on which the JATS schema materials have been treated as public domain):

> Information that is created by or for the US government on this site is
> within the public domain. Public domain information on the National Library
> of Medicine (NLM) Web pages may be freely distributed and copied. However,
> it is requested that in any subsequent use of this work, NLM be given
> appropriate acknowledgment.

Acknowledged here, as requested. Note `module-ali.xsd` derives from the NISO
ALI metadata maintenance scheme (its header documents the ALI 1.01 lineage);
it is vendored exactly as NLM publishes it within the JATS package.

## Group 2 — W3C MathML closure (`standard-modules/mathml2/**`)
In-file header (verbatim): "Copyright © 2002 World Wide Web Consortium,
(Massachusetts Institute of Technology, Institut National de Recherche en
Informatique et en Automatique, Keio University). All Rights Reserved."
No specific license text is embedded. Treated as W3C-encumbered material;
consult W3C's licensing pages for the terms applicable to the 2002-era
MathML schema work before redistribution outside this repository.

## Group 3 — Library of Congress METS XLink schema (`standard-modules/xlink.xsd`)
In-file header (verbatim): "METS XLink Schema, v. 2, Nov. 15, 2004 —
Downloaded 27 April 2012 from http://www.loc.gov/standards/mets/xlink.xsd
and modified as noted" (notes list cosmetic line-break changes and a
top-level `xlink:type` declaration). This is a Library-of-Congress-published
schema modified by NLM, not a W3C notice; see the LOC METS site for terms.

## Group 4 — W3C xml namespace schema (`standard-modules/xml.xsd`)
The W3C "About the XML namespace" document schema; its header identifies
w3.org as the origin. No explicit license block inside the file; see
https://www.w3.org/XML/1998/namespace for the authoritative terms.

## Correction history
* 2026-11-28: first version overclaimed blanket public-domain status for the
  whole closure; independent review (gpt-6.2-sol) required per-group
  provenance, which this document implements.
