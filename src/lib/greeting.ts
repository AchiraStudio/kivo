// "Selamat pagi/siang/sore/malam", by the hour. Used by the dashboard and the AI window.
export const greeting = (hour = new Date().getHours()) =>
  hour < 11 ? 'Selamat pagi' : hour < 15 ? 'Selamat siang' : hour < 18 ? 'Selamat sore' : 'Selamat malam';
