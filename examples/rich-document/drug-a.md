# 架空の作用機序

薬 A、受容体 R、実験、資料はすべて架空です。

<fuzukue:grid id="overview" columns="2fr 1fr" gap="12px">
<fuzukue:cell id="text-cell">
<fuzukue:focus id="binding-focus" figure="mechanism-a" highlight="binding">
<fuzukue:markdown id="intro">
### 結合の仮説

薬 A と受容体 R の結合を仮定し、濃度 $c < 2$ の範囲を考えます。A & R の結合は、図では破線で表します。
</fuzukue:markdown>
<fuzukue:markdown id="binding-source-link">
[資料中の抜粋へ](#ref-binding)
</fuzukue:markdown>
</fuzukue:focus>
<fuzukue:markdown id="discussion">
### 測定条件

架空の測定では、受容体 R の量をそろえた二つの試料を用意し、片方だけに薬 A を加えます。両方の試料で同じ時間だけ信号を記録します。

| 試料 | 薬 A | 観測量 |
| --- | --- | --- |
| 比較用 | なし | 背景信号 |
| 測定用 | あり | 背景を含む信号 |

### 信号の比較

測定用の信号 $S$ から比較用の信号 $S_0$ を引き、差 $D$ を求めます。

$$
D = S - S_0
$$

背景信号の変動が大きい場合、一回の測定から差の有無を判断できません。ここでは独立した繰り返し測定を想定します。

### 解釈の範囲

信号の差だけでは、薬 A が受容体 R に直接結合したかどうかは判定できません。観測条件を変えて同じ差が出るかを調べ、結合を直接測る別の手法と照合する必要があります。

### 残っている検証

原典の数値、測定条件、対照群の記述を照合する作業を残しています。図に根拠を登録しても、照合が終わるまで辺は未検証のままです。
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

<fuzukue:materials id="materials">
<fuzukue:tabs id="evidence-tabs">
<fuzukue:tab id="conditions-tab" label="測定条件">
<fuzukue:markdown id="measurement-note">
#### 測定メモ

二つの試料は同じ温度と時間で測定したと仮定します。以下の抜粋は観察の記録だけを示します。条件の一覧と対照の取り方は照合待ちです。
</fuzukue:markdown>
</fuzukue:tab>
<fuzukue:tab id="excerpt-tab" label="実験記録">
<fuzukue:markdown id="ref-binding" verification="unverified" origin="paper-a.txt#L3-L4">
#### 実験記録の抜粋

架空の実験では、薬 A を加えた試料で受容体 R に関連する信号が観察された。直接結合を確かめる測定は行っていない。
</fuzukue:markdown>
</fuzukue:tab>
</fuzukue:tabs>
<fuzukue:markdown id="follow-up">
#### 照合の記録

薬 A を加えていない試料の信号を確認し、同じ条件で測った記録を探します。抜粋と原典の文言を照合した後に、図の根拠状態を見直します。
</fuzukue:markdown>
</fuzukue:materials>

## 検証後に更新する項目

結合を直接測定した資料が得られたら、その測定条件を本文に追記します。背景信号しか観察されなかった場合も、図の根拠状態と資料への参照を残します。
