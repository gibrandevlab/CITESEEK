-- Jalankan sekali dengan user MySQL yang boleh membuat database,
-- misalnya root di container dev_mysql. File ini TIDAK dijalankan otomatis
-- oleh aplikasi.
--
--   docker exec -i dev_mysql mysql -uroot -p < sql/create_databases.sql
--
-- Ganti USER/PASSWORD di citeseek/.env dengan user yang punya akses ke kedua
-- database ini.

CREATE DATABASE IF NOT EXISTS `citeseek`
    CHARACTER SET utf8mb4
    COLLATE utf8mb4_0900_ai_ci;

-- Database khusus `cargo test` (nama database dipaksa oleh tes; data di
-- DATABASE_URL tidak pernah disentuh).
CREATE DATABASE IF NOT EXISTS `citeseek_test`
    CHARACTER SET utf8mb4
    COLLATE utf8mb4_0900_ai_ci;
