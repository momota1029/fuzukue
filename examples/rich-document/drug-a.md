# 架空の作用機序

この文書の薬 A、受容体 R、実験、資料はすべて架空のものです。

<fuzukue:grid id="overview" columns="2fr 1fr" gap="12px">
<fuzukue:cell id="text-cell">
<fuzukue:focus id="binding-focus" figure="mechanism-a" highlight="binding">
<fuzukue:markdown id="intro">
薬 A と受容体 R の結合は仮説です。濃度 $c < 2$ を考えます。
根拠は [資料中の抜粋](#ref-binding) を参照してください。
</fuzukue:markdown>
</fuzukue:focus>
<fuzukue:markdown id="discussion">
この仮説は未検証であり、実際の薬効を示すものではありません。
</fuzukue:markdown>
</fuzukue:cell>
<fuzukue:cell id="figure-cell">
<fuzukue:sticky id="sticky-mechanism" target="mechanism-a" within="overview">
<fuzukue:mechanism id="mechanism-a" title="架空の機序">
<fuzukue:node id="drug-a" kind="drug" label="薬 A"/>
<fuzukue:node id="receptor-r" kind="receptor" label="受容体 R"/>
<fuzukue:edge id="binding" from="drug-a" to="receptor-r" kind="bind" evidence="unverified" source="ref-binding"/>
</fuzukue:mechanism>
</fuzukue:sticky>
</fuzukue:cell>
</fuzukue:grid>

<fuzukue:materials id="materials" title="資料">
<fuzukue:markdown id="ref-binding" verification="unverified" origin="paper-a.pdf#page=3">
架空の実験では薬 A と受容体 R の結合が観察された。
</fuzukue:markdown>
</fuzukue:materials>
