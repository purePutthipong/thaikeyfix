# คู่มือปล่อย thaikeyfix ขึ้น GitHub Releases + winget

ทำครั้งแรกใช้เวลาราว 15–30 นาที หลังจากนั้นการออกเวอร์ชันใหม่เหลือแค่ 3 คำสั่ง

---

## ส่วนที่ 1 — ครั้งแรกครั้งเดียว: เอาโค้ดขึ้น GitHub

ต้องมี [git](https://git-scm.com/download/win) ติดตั้งในเครื่องก่อน

1. สร้าง repo เปล่าบนเว็บ GitHub: ไปที่ <https://github.com/new>
   - Owner: `nchotenin-tech`, Repository name: `thaikeyfix`, เลือก **Public**
   - **อย่า**ติ๊ก Add README / .gitignore / license (เรามีในเครื่องแล้ว)

2. ย้ายไฟล์ workflow เข้าที่ก่อน (ไฟล์ถูกวางไว้ที่รากโปรเจกต์ในชื่อ
   `setup-release-workflow.yml` เพราะเครื่องมือเขียนไฟล์เข้าโฟลเดอร์
   `.github\workflows` ตรง ๆ ไม่ได้) — เปิด PowerShell ในโฟลเดอร์โปรเจกต์
   (`C:\Users\ident\cowork\languageconv`) แล้วรัน:

   ```powershell
   New-Item -ItemType Directory -Force .github\workflows | Out-Null
   Move-Item setup-release-workflow.yml .github\workflows\release.yml
   ```

3. จากนั้นในหน้าต่างเดิม รัน:

   ```powershell
   git init
   git add .
   git commit -m "thaikeyfix v0.1.0: layout fixer + language-switch sound + save clipboard PNG"
   git branch -M main
   git remote add origin https://github.com/nchotenin-tech/thaikeyfix.git
   git push -u origin main
   ```

   (ครั้งแรก git จะเปิดหน้าล็อกอิน GitHub ให้ยืนยันตัวตน)

   หมายเหตุ: `.gitignore` กัน `target/`, `thaikeyfix.exe` และ `thaikeyfix.zip`
   ที่ค้างอยู่ในโฟลเดอร์ไม่ให้ขึ้น repo อยู่แล้ว ไม่ต้องลบเอง

## ส่วนที่ 2 — ออก Release (ทำซ้ำได้ทุกเวอร์ชัน)

แค่ติด tag เวอร์ชันแล้ว push — GitHub Actions จะ build บนเครื่อง Windows
ของ GitHub, รันเทสต์, แล้วแนบ `thaikeyfix-v0.1.0-x64.exe` + `.zip`
ขึ้นหน้า Releases ให้เองอัตโนมัติ (นิยาม workflow อยู่ที่
`.github/workflows/release.yml`)

```powershell
git tag v0.1.0
git push --tags
```

รอ 3–5 นาที ดูสถานะได้ที่แท็บ **Actions** ของ repo เสร็จแล้วไฟล์จะอยู่ที่
<https://github.com/nchotenin-tech/thaikeyfix/releases>

เวอร์ชันถัดไป: แก้ `version` ใน `Cargo.toml` (เช่น 0.2.0) → commit → push →
`git tag v0.2.0` → `git push --tags` จบ

## ส่วนที่ 3 — ส่งเข้า winget (ทำหลังมี Release แรกแล้ว)

ใช้เครื่องมือทางการของ Microsoft ชื่อ **wingetcreate** ซึ่งจะสร้างไฟล์
manifest, fork repo `microsoft/winget-pkgs` และเปิด Pull Request ให้เอง
ทั้งหมด:

```powershell
winget install Microsoft.WingetCreate
wingetcreate new https://github.com/nchotenin-tech/thaikeyfix/releases/download/v0.1.0/thaikeyfix-v0.1.0-x64.exe
```

ตอบคำถามที่มันถามประมาณนี้:

| คำถาม | คำตอบที่แนะนำ |
|---|---|
| Installer type | **portable** (exe เดี่ยว ไม่มีตัวติดตั้ง) |
| Package identifier | `Nitichote.Thaikeyfix` |
| Publisher | `nitichote` |
| Package name | `thaikeyfix` |
| License | `MIT` |
| Command alias | `thaikeyfix` |
| Short description | Fix Thai/English mistyped text, language-switch sound, save clipboard image to PNG |

จบแล้วเลือกให้ submit — มันจะขอ token GitHub แล้วเปิด PR ให้ จากนั้นรอ
บอทตรวจอัตโนมัติ + คนของ Microsoft อนุมัติ (ปกติไม่กี่วัน) พอ merge แล้ว
ใคร ๆ ก็ติดตั้งได้ด้วย:

```powershell
winget install Nitichote.Thaikeyfix
```

อัปเดตเวอร์ชันบน winget ครั้งถัดไป (หลังออก Release ใหม่):

```powershell
wingetcreate update Nitichote.Thaikeyfix `
  -u https://github.com/nchotenin-tech/thaikeyfix/releases/download/v0.2.0/thaikeyfix-v0.2.0-x64.exe `
  -v 0.2.0 --submit
```

## เรื่องที่ควรรู้

- **SmartScreen:** exe ที่ไม่ได้เซ็นด้วยใบรับรอง เวลาคนดาวน์โหลดจากเว็บแล้ว
  ดับเบิลคลิกอาจเจอหน้าฟ้า "Windows protected your PC" (กด More info →
  Run anyway ได้) ติดตั้งผ่าน winget จะเนียนกว่า และเมื่อมีคนใช้มากขึ้น
  คำเตือนจะค่อย ๆ หายไปเอง ถ้าวันหนึ่งอยากตัดปัญหานี้ถาวรค่อยพิจารณา
  code signing (เช่น Azure Trusted Signing)
- **ห้ามลบ Release เก่า** ที่ winget ชี้อยู่ เพราะ URL ใน manifest
  ต้องดาวน์โหลดได้ตลอด
- ตัวเลขเวอร์ชันใน `Cargo.toml`, tag (`vX.Y.Z`) และที่ส่ง winget
  ควรตรงกันเสมอ
