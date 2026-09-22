-- db-query3: 联表练习
SELECT u.name FROM users u JOIN orders o ON o.user_id = u.id;
