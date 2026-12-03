-- Second database for the PHP integration tests, so they never touch the
-- data of the development server next to them.
CREATE DATABASE IF NOT EXISTS bakkit_test CHARACTER SET utf8mb4 COLLATE utf8mb4_bin;
GRANT ALL PRIVILEGES ON bakkit_test.* TO 'bakkit'@'%';
